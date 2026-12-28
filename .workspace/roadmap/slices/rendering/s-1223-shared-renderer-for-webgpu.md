---
id: s-1223
slug: shared-renderer-for-webgpu
status: deferred
area: [client]
surface: [web, desktop]
depends_on: [s-1222, s-1216]
---

# s-1223 — 描画の共通化と WebGPU 対応

> 対応 Issue: [#1223](https://github.com/FRICK-ELDY/alchemy/issues/1223)  
> 親計画: [tech-fit-hardening-plan.md](../../memo/tech-fit-hardening-plan.md) · 参照: [web_surface_plan.md](../../web_surface_plan.md) · [09_client_workspace.md](../../../0_doc/architecture/current/09_client_workspace.md) · [10_client_app.md](../../../0_doc/architecture/current/10_client_app.md)

**届ける結果（体感 1 文）:** ブラウザからも Desktop と同じ描画の仕組みで 3D のワールドを見られる。

## 背景

- Web Guest は Canvas 2D のプレビューで、ワールド描画は `client/app` に閉じている。
- 目標アーキテクチャは Wasm + WebGPU への単一コードベース展開を掲げている。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| ワールド描画の中核をプラットフォーム非依存の層へ切り出す | Web での全機能の同等化 |
| 同じ描画コードが WebGPU で動く | WebGL へのフォールバック |

## Phase

1. 切り出し範囲の設計
2. 共通描画層の抽出
3. WebGPU での最小描画

## 完了条件

- [ ] 共通描画層が Desktop と WebGPU の両方でビルドできる
- [ ] ブラウザで最小のシーンを描画できる
- [ ] [09_client_workspace.md](../../../0_doc/architecture/current/09_client_workspace.md)・[10_client_app.md](../../../0_doc/architecture/current/10_client_app.md)・[client.md](../../../0_doc/architecture/client.md) をコードと同じ PR で更新する
- [ ] 関連する `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が緑

## 主変更境界

- `client/app/src/scene/gpu/`
- `client/client-core/`
- `client/web-guest/`

← [親計画](../../memo/tech-fit-hardening-plan.md) · [目次](../../README.md)
