---
id: s-985
slug: garden-scenery
status: done
area: [client, docs]
surface: [desktop]
depends_on: [s-984, s-987]
---

# s-985 — 庭の任意景観・粒子・品質設定（garden-scenery）

> 対応 Issue: [#985](https://github.com/FRICK-ELDY/alchemy/issues/985)

**届ける結果（体感 1 文）:** 余力のある端末では空の階調・遠景・粒子で庭の景色が豊かに育ち、低負荷設定や素材欠落時でも最小版の操作が止まらない。

根拠: [alchemy-gateway-plan.md](../../memo/alchemy-gateway-plan.md)（§4）· [alchemy-gateway-slice-plan.md](../../memo/alchemy-gateway-slice-plan.md)（C. 最初から触れる庭）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 空の階調・遠景・粒子の順で段階追加し、CPU 準備と GPU 反映を分離して 1 フレームの転送量・常駐量に上限を置く | 実時間の背景ぼかし（backdrop blur）の追加 |
| 素材欠落・読み込み中の入室・低負荷設定・動きを減らす設定時は装飾を落として最小版を維持する | 外部ネットワークからのアセット取得や新規依存の追加 |
| 初回・操作中・装飾後を同条件で計測し、予算超過時は装飾を外して再評価できる | |

## 完了条件

- [x] 空の階調・遠景・粒子を非同期準備・転送上限付きで描画し、低負荷／動きを減らす設定で静的な最小版へ切り替えられる
- [x] 素材欠落・読み込み中の入室でクラッシュや最小版の破綻がないことをテストで固定する
- [x] 初回・操作中・装飾後の CPU/GPU 時間とメモリ増分を同条件で計測し、予算内に収まること（超過時は装飾を落として再評価）を記録する
- [x] 変更ファイルが 500 行以下ルールを満たし、`cargo fmt`・`clippy --all-targets -D warnings`・関連テストが通る。完了 PR で `status: done`・`Closes #985`

## 同条件計測結果（ユニットハーネス実測）

- 条件: `client` debug テストビルド（`gateway_scene::scenery::metrics_tests::same_condition_measurement_initial_interacting_decorated_and_budget_fallback_reevaluation`、各フェーズ 200 回反復、アスペクト比 `16:9`、オフセンター `focus_offset = [0.18, 0.0]`）
- 上限契約:
  - 1 フレーム GPU 転送上限 `MAX_SCENERY_UPLOAD_BYTES_PER_FRAME = 1024 B`
  - 任意景観常駐メモリ上限 `MAX_SCENERY_RESIDENT_BYTES = 16384 B`（16 KiB）
  - 既定フレーム予算 `GardenPerfBudget::default()`: CPU ≤ `2.0 ms`・GPU ≤ `4.0 ms`
- 計測値:
  - **初回（Initial・最小版）**: CPU `0.0062 ms` / GPU 推計 `0.35 ms` / メモリ増分 `0 B` / ピーク転送 `0 B/frame` → 予算内
  - **操作中（Interacting・最小版＋ドラッグ／橋構築）**: CPU `0.0077 ms` / GPU 推計 `0.45 ms` / メモリ増分 `0 B` / ピーク転送 `0 B/frame` → 予算内
  - **装飾後（Decorated・空の階調＋遠景 12 個＋粒子 48 個［1 インスタンスドローコール］）**: CPU `0.0047 ms` / GPU 推計 `0.85 ms` / メモリ増分 `8400 B`（≤ `16384 B`） / ピーク転送 `992 B/frame`（≤ `1024 B/frame`） → 予算内
  - **超過時フォールバック再評価（`max_gpu_ms = 0.60 ms` の厳格予算注入）**: `enforce_budget` が `ExceededFallbackToMinimal` を返して即時 `MinimalStatic` へ降格（メモリ増分 `0 B`・転送 `0 B/frame`・遠景 0・粒子 0）、再評価 `MinimalReEvaluated` が `WithinBudget` に収まることを自動テストで固定

## 主変更境界

- `client/app/src/gateway_scene/`（`scenery/{mod,quality,assets,worker,frame,staging,gpu,metrics,tests,metrics_tests}.rs`・`renderer.rs`・`gpu.rs`・`shaders.rs`・`handoff.rs`・`scene.rs`）
- `client/app/src/surface/desktop/`（`mod.rs`・`run.rs`・`winit_handler/{garden_input,redraw}.rs`・`gpu/renderer.rs`）
- `.workspace/0_doc/architecture/{client.md,current/10_client_app.md}`

← [スライス計画書](../../memo/alchemy-gateway-slice-plan.md) · 前: [s-984](s-984-garden-handoff.md) / [s-987](s-987-gateway-preferences.md)
