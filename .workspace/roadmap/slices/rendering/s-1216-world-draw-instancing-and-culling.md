---
id: s-1216
slug: world-draw-instancing-and-culling
status: planned
area: [client, shared-sim]
surface: [desktop, vr]
depends_on: [s-1215]
---

# s-1216 — ワールド描画のインスタンシングと視錐台カリング

> 対応 Issue: [#1216](https://github.com/FRICK-ELDY/alchemy/issues/1216)  
> 親計画: [tech-fit-hardening-plan.md](../../memo/tech-fit-hardening-plan.md) · [10_client_app.md](../../../0_doc/architecture/current/10_client_app.md)

**届ける結果（体感 1 文）:** 物体の多いワールドでも描画が重くなりにくい。

## 背景

- `client/app/src/scene/gpu/draw_pass.rs` はサブメッシュごとに bind group を切り替えて 1 回ずつ描画している。
- `Uniforms` は `view_proj` と `camera_pos` を描画ごとに重複して持つ。
- ワールド描画の準備処理に視錐台カリングがない。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| カメラ定数を視点単位（XR の左右の目、平面ミラーなど）に切り出し、物体ごとの情報を storage buffer に置く | GPU 駆動のオクルージョンカリング |
| 同じメッシュとマテリアルの描画をインスタンシングでまとめる | マルチビュー描画 |
| 視界外の物体を描画しない。境界の判定は保守的に行う | — |
| 見た目と定常フレームのゼロ確保を維持する | — |

## Phase

1. カメラ定数の分離と視錐台カリング
2. storage buffer 化とインスタンシング

## 完了条件

- [ ] 視界外の物体が描画リストに入らないテストがある
- [ ] 同じメッシュとマテリアルの物体が 1 回の draw call で描かれる
- [ ] 変更前後の draw call 数とフレーム時間を記録する
- [ ] XR の左右の目と平面ミラーが、それぞれの視点のカメラ定数で描かれる
- [ ] 既存の描画テストと Shader AST の出力テストが緑
- [ ] [10_client_app.md](../../../0_doc/architecture/current/10_client_app.md) をコードと同じ PR で更新する
- [ ] 関連する `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が緑

## 主変更境界

- `client/app/src/scene/gpu/draw_pass.rs`
- `client/app/src/scene/gpu/draw_prepare/`
- `client/app/src/scene/gpu/uniform_pool.rs`
- `client/app/src/scene/pose_uniforms/uniforms.rs`
- `client/app/src/shader.wgsl`
- `client/app/src/shader_mirror_surface.wgsl`
- `client/app/src/shader_skinned.wgsl`
- `client/app/src/shader_toon.wgsl`
- `client/app/src/shader_toon_skinned.wgsl`
- `client/shared-sim/src/shader_ast/wgsl_emit/preamble.rs`

← [親計画](../../memo/tech-fit-hardening-plan.md) · [目次](../../README.md)
