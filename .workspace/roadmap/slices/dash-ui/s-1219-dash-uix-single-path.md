---
id: s-1219
slug: dash-uix-single-path
status: planned
area: [client]
surface: [desktop, vr]
depends_on: [s-1120]
retires: [dash-dual-render-hit-path]
---

# s-1219 — Dash の描画とヒット判定を 1 つの経路にまとめる

> 対応 Issue: [#1219](https://github.com/FRICK-ELDY/alchemy/issues/1219)  
> 親計画: [tech-fit-hardening-plan.md](../../memo/tech-fit-hardening-plan.md) · 参照: [alchemy-uix-plan.md](../../memo/alchemy-uix-plan.md) · [10_client_app.md](../../../0_doc/architecture/current/10_client_app.md)

**届ける結果（体感 1 文）:** Dash の表示とクリック判定が同じ仕組みから作られ、画面更新のたびに二重の構築が走らない。

## 背景

- `client/app/src/system_ui/dash/uix_pages/layer_host.rs` は同期のたびに新しい `SceneStore` を作って `UixEngine` を動かす。
- 本番で使われる出力は `hit_test_with_rect` と `widget_rect` だけで、焼き込んだ描画プリミティブはテストからしか参照されない。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 描画とヒット判定を同じ経路から得る | Dash の見た目の刷新 |
| モーダルの遮断、マスク、パスワード欄の扱いを維持する | spatial_lens 全体の書き換え |
| 更新のたびに `SceneStore` を作り直さない | — |

## Phase

1. ヒット判定を直接行うか、描画まで UixEngine に寄せるかを決めて記録する
2. 採用した経路への移行と不要な経路の削除

## 引退条件と目標レビュー期日

- **引退対象**: `dash-dual-render-hit-path`（描画とヒット判定を別々に構築する現行構成）
- **引退条件**: 採用した 1 つの経路で全 Dash ページの描画とヒット判定が動き、既存の操作テストが通ること。
- **目標レビュー期日**: **`2027-03-31`**（期日までに条件未達なら、本スライスに延期理由と新期日を記録する）

## 完了条件

- [ ] 採用する経路と理由を本スライスに記録する
- [ ] 描画とヒット判定が同じ経路から得られる
- [ ] 既存の Dash 操作テストが緑
- [ ] [alchemy-uix-plan.md](../../memo/alchemy-uix-plan.md) を採用した方針に合わせて更新する
- [ ] [10_client_app.md](../../../0_doc/architecture/current/10_client_app.md) をコードと同じ PR で更新する
- [ ] 関連する `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が緑

## 主変更境界

- `client/app/src/system_ui/dash/`
- `client/app/src/world_ui/`

← [親計画](../../memo/tech-fit-hardening-plan.md) · [目次](../../README.md)
