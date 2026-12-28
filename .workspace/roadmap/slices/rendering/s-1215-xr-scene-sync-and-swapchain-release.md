---
id: s-1215
slug: xr-scene-sync-and-swapchain-release
status: planned
area: [client]
surface: [vr, desktop]
---

# s-1215 — XR の描画同期を Desktop とそろえ、GPU 待ちをなくす

> 対応 Issue: [#1215](https://github.com/FRICK-ELDY/alchemy/issues/1215)  
> 親計画: [tech-fit-hardening-plan.md](../../memo/tech-fit-hardening-plan.md) · [10_client_app.md](../../../0_doc/architecture/current/10_client_app.md)

**届ける結果（体感 1 文）:** VR でも Desktop と同じマテリアルとライトでワールドが見え、描画の待ち時間が減る。

## 背景

- `apply_frame_material_light` は Desktop の `client/app/src/surface/desktop/gpu/renderer.rs` からしか呼ばれていない。
- XR は独自の `SceneGpu` を持つため、マテリアル・ライト・Dual-AST の GPU 状態が更新されない。
- `client/app/src/surface/xr/wgpu_session/loop_run.rs` は swapchain 解放前に `poll(Maintain::Wait)` で GPU 完了を待つ。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| フレーム開始時の同期を `SceneGpu` の共通関数にまとめ、Desktop と XR の両方から呼ぶ | XR 専用の描画品質調整 |
| 同じキューへ投入済みであることを前提に、swapchain 解放前の CPU 待ちをなくす | Vulkan 以外の OpenXR バックエンド |
| XR の 1 フレームあたりの submit 回数を見直す | — |

## 完了条件

- [ ] XR 経路でマテリアル・ライト・Dual-AST の状態が反映されるテストがある
- [ ] `Maintain::Wait` を外し、XR 実機またはエミュレーターで表示の乱れがないことを確認する
- [ ] 変更前後のフレーム時間を記録する
- [ ] [10_client_app.md](../../../0_doc/architecture/current/10_client_app.md)・[client.md](../../../0_doc/architecture/client.md) をコードと同じ PR で更新する
- [ ] 関連する `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が緑

## 主変更境界

- `client/app/src/scene/gpu/frame_sync.rs`
- `client/app/src/surface/xr/wgpu_session/`
- `client/app/src/surface/desktop/gpu/renderer.rs`

← [親計画](../../memo/tech-fit-hardening-plan.md) · [目次](../../README.md)
