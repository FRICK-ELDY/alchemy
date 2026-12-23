---
id: s-995
slug: xr-garden
status: done
area: [client, docs]
surface: [vr]
depends_on: [s-994, s-984]
---

# s-995 — XR での「錬成の庭」両眼描画と両手操作（xr-garden）

> 対応 Issue: [#995](https://github.com/FRICK-ELDY/alchemy/issues/995)

**届ける結果（体感 1 文）:** VR でもログイン前から目の前の結晶を手で選んで台座に置き、橋を完成させる体験を両眼・両手で試せる。

根拠: [alchemy-gateway-plan.md](../../memo/alchemy-gateway-plan.md)（§2・§5・§6）· [alchemy-gateway-slice-plan.md](../../memo/alchemy-gateway-slice-plan.md)（F. XR での体験）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| XR 両眼描画と左右手入力で「錬成の庭」の結晶選択・台座配置・橋完成を提供する | 頭部追従の背景移動・自動カメラ演出（VR 酔い防止） |
| 共有ワールドの Grab 経路を呼ばず、Dash 越しの誤掴みや hotswitch 所有権交代時の押し残りを防ぐ | 庭の状態の共有・永続化 |
| 対象 HMD のフレーム予算を実測し、装飾を落としても操作性を保つ | |

## 対象 HMD フレーム予算実測（90 Hz / 11.11 ms 枠）

- 庭パス割り当て予算（`GardenPerfBudget::xr_hmd_90hz()`）: CPU ≤ `1.5 ms`、GPU ≤ `2.5 ms`、任意景観常駐メモリ増分 ≤ `16 KiB`、任意景観チャンクステージング転送上限 ≤ `1024 B/frame`
- 同条件ステレオ両眼計測（200 フレーム反復、`surface::xr::core::garden_tests::xr_garden_hmd_90hz_frame_budget_measurement_and_downgrade_preserves_interaction`）:
  - Minimal 初期（両眼投影＋シーン構築）: CPU `0.0071 ms`、常駐増分 `0 B`、景観ステージング転送 `0 B`
  - Decorated（SkyGradient + DistantScenery + Particles 適用後）: CPU `0.0080 ms`、常駐増分 `8400 B`（≤ `16384 B`）、景観ステージングピーク転送 `992 B/frame`（≤ `1024 B`）。※毎眼の `view_proj` 反映用 uniform 差替は実使用スロット分のみ `queue.write_buffer` で更新。GPU 時間（`gpu_ms`）はヘッドレス単体テスト上の推定値で、実機 GPU プロファイルは環境依存のため非保証
  - 予算超過時フォールバック: `enforce_budget` で即座に `GardenSceneryMode::MinimalStatic`（常駐増分 `0 B`）へ降格し、装飾を落とした状態でも左右手での橋完成操作が成立することをテストで固定

## 完了条件

- [x] 左右眼で結晶・台座・橋の位置が一致し、左右どちらの利き手でも橋を完成できることをテストおよび XR Emulator 結線で固定する（実 HMD 確認は環境依存のため手動確認枠）
- [x] Dash 越しの誤掴みがないこと、hotswitch 所有権交代時に入力や掴みが残らないこと、共有ワールド Grab を呼ばないことをテストで固定する
- [x] 対象 HMD のフレーム予算を実測記録し、[`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md)・[`client.md`](../../../0_doc/architecture/client.md) を同一 PR で更新する
- [x] 変更ファイルが 500 行以下ルールを満たし、`cargo fmt`・`clippy --all-targets -D warnings`・関連テストが通る。完了 PR で `status: done`・`Closes #995`

## 主変更境界

- `client/app/src/gateway_scene/`（`hit_test.rs`・`xr_interaction.rs`・`shaders.rs`・`gpu.rs`・`gpu_xr.rs`・`renderer.rs`・`scenery/{gpu,gpu_xr,metrics}.rs`）
- `client/app/src/surface/xr/`（両眼描画・左右手入力・hotswitch）・`client/app/src/surface/xr_emu/mod.rs`

← [スライス計画書](../../memo/alchemy-gateway-slice-plan.md) · 前: [s-994](s-994-xr-dash-viewport.md) / [s-984](s-984-garden-handoff.md)
