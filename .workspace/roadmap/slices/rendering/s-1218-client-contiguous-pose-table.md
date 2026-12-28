---
id: s-1218
slug: client-contiguous-pose-table
status: planned
area: [client]
surface: [desktop, vr]
depends_on: [s-1094]
---

# s-1218 — クライアントのポーズ管理を連続配列にする

> 対応 Issue: [#1218](https://github.com/FRICK-ELDY/alchemy/issues/1218)  
> 親計画: [tech-fit-hardening-plan.md](../../memo/tech-fit-hardening-plan.md) · [10_client_app.md](../../../0_doc/architecture/current/10_client_app.md)

**届ける結果（体感 1 文）:** 物体の多いルームでも、受信したフレームの反映で CPU とメモリ確保が増えにくい。

## 背景

- `client/app/src/bus/frame/apply.rs` は適用のたびにワールド全体の HashMap を作り直す。
- `ConcurrentSlab` は更新ごとに `Box::new` し、`WorldTable` は公開時に全エンティティを走査する。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| ポーズを連続した配列で持ち、不変のスナップショットとして読み手に渡す | 複数の書き手の並列化 |
| 読み手が書き手のロックを待たない性質を維持する | 読み手が保持しているスナップショットの即時再利用 |
| 退室や世代交代で古いポーズが残らない | `override_table` の構造変更 |

## 設計方針

- 書き手は、どの読み手も保持していない面だけを再利用する。空きがなければ新しい面を確保し、読み手を待たない。
- `ConcurrentSlab` は `override_table` などが使い続けるため、その挙動は変えない。

## 完了条件

- [ ] フレーム適用の定常経路でワールド全体の HashMap を確保しない
- [ ] 読み手が古いスナップショットを保持している間も書き手が待たず、読み手の内容が変わらないテストがある
- [ ] 退室・世代交代・削除の既存テストが緑
- [ ] 変更前後の適用時間と確保回数を記録する
- [ ] [09_client_workspace.md](../../../0_doc/architecture/current/09_client_workspace.md)・[10_client_app.md](../../../0_doc/architecture/current/10_client_app.md) をコードと同じ PR で更新する
- [ ] 関連する `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が緑

## 主変更境界

- `client/app/src/bus/frame/apply.rs`
- `client/app/src/scene/shared_state/world_table.rs`
- `client/app/src/sync/`
- `client/app/src/scene/pose_uniforms/world_state.rs`
- `client/pool/src/`

← [親計画](../../memo/tech-fit-hardening-plan.md) · [目次](../../README.md)
