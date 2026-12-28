---
id: s-1181
slug: pending-mesh-shared-ownership
status: planned
area: [client]
surface: [desktop, vr]
depends_on: [s-1094]
---

# s-1181 — pending mesh の複製を抑える

> 対応 Issue: [#1181](https://github.com/FRICK-ELDY/alchemy/issues/1181)  
> 親計画: [tech-fit-hardening-plan.md](../../memo/tech-fit-hardening-plan.md) · [10_client_app.md](../../../0_doc/architecture/current/10_client_app.md)

**届ける結果（体感 1 文）:** メッシュの読み込みや差し替えのときに、CPU メッシュ全体の複製で処理が詰まらない。

## 背景

- `PublishedArc::write` は書き込み開始時と公開時に値を複製する。
- `PendingWorldMeshState` は `CpuMesh` を所有しており、`pending_mesh_if_newer` でも複製される。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| メッシュ本体を `Arc` で共有し、abort や no-op で本体を複製しない | GPU 側のメッシュ管理の変更 |
| 読み手の lock-free `load` 契約を維持する | — |

## 完了条件

- [ ] abort / no-op の書き込みでメッシュ本体が複製されない
- [ ] 公開時の二重複製がなくなる
- [ ] 既存の remount テストが緑
- [ ] [10_client_app.md](../../../0_doc/architecture/current/10_client_app.md) をコードと同じ PR で更新する
- [ ] 関連する `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が緑

## 主変更境界

- `client/app/src/scene/shared_state/published.rs`
- `client/app/src/scene/shared_state/remount.rs`
- `client/app/src/scene/pose_uniforms/world_state.rs`

← [親計画](../../memo/tech-fit-hardening-plan.md) · [目次](../../README.md)
