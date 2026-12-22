---
id: s-986
slug: gateway-colors
status: done
area: [client, docs]
surface: [desktop, vr]
---

# s-986 — sRGB/Linear 色検証とコントラスト・役割トークン整備（gateway-colors）

> 対応 Issue: [#986](https://github.com/FRICK-ELDY/alchemy/issues/986)

**届ける結果（体感 1 文）:** 濃い紺のパネルと明るい主ボタンの文字がくっきり読め、通常・押下・フォーカス・無効の状態が一目で区別できる。

根拠: [alchemy-gateway-plan.md](../../memo/alchemy-gateway-plan.md)（§5）· [alchemy-gateway-slice-plan.md](../../memo/alchemy-gateway-slice-plan.md)（D. 読みやすさと設定）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 既知の色見本を通して sRGB / Linear 変換・透過合成・Dash 静的キャッシュ・直接描画の実出力を検証する | 既存の Spatial Lens や World UI の一括変色 |
| 主操作の前景色（`on_accent`）・面（`surface`）・輪郭（`outline`）・フォーカス（`focus_ring`）を役割トークンとして分離する | 実時間の背景ぼかし（backdrop blur）の追加 |
| 明暗両方の背景上で通常文字のコントラスト比 4.5:1 以上を目標に実測・調整する | 新規依存パッケージの追加 |

## 完了条件

- [x] 色見本を用いた sRGB / Linear・透過合成の検証テストを追加し、デザイン指定値と出力値の変換規約を明確化する
- [x] `ui-core` の `Theme` / `ColorRoles` に `on_accent` 等の役割トークンを追加し、Primary ボタン等の文字コントラストを改善する
- [x] 通常・押下・フォーカス・無効が視覚的に判別でき、明暗背景でのコントラスト比実測結果を記録する
- [x] 変更ファイルが 500 行以下ルールを満たし、`cargo fmt`・`clippy --all-targets -D warnings`・関連テストが通る。完了 PR で `status: done`・`Closes #986`

## 主変更境界

- `client/ui-core/src/{color,theme,style,paint,interaction,builder/{controls,frame}}.rs`、`client/ui-core/tests/color_states.rs`
- `client/app/src/system_ui/{ui_bridge,dash/worlds/welcome,dash/chrome/bars}.rs`
- `client/app/src/spatial_lens/gpu/color_pipeline_tests.rs`（Dash 静的キャッシュおよび直接描画経路）

---

## 色空間変換規約と検証結果

1. **入力規約**: `alchemy_ui_core::Color` は **Linear RGBA `[0.0, 1.0]`**（alpha は線形カバレッジ）。デザイン指定の sRGB 16 進値（例 `#4FD1C5`）は `Color::from_srgb` / `Color::from_srgb_u8`（IEC 61966-2-1 EOTF）を通して Linear に変換する。
2. **パイプライン検証（二重変換なし）**:
   - **直接描画** (`color_pipeline` → sRGB target): `GpuUiPrim` の 8-bit Linear 値を `instanced_prim.wgsl::unpack_rgba` で Linear 復元 → Premultiplied Alpha 出力 → GPU が Linear 空間で `PREMULTIPLIED_ALPHA_BLENDING` を実行し、書き出し時にハードウェア Linear → sRGB エンコードする。
   - **Dash 静的キャッシュ** (`surface_bake_pipeline` → `surface_cache` [sRGB] → `lod1_pipeline` → sRGB target): 透過クリア済み sRGB テクスチャへ Linear Premul 合成・sRGB エンコード格納し、`lod1_plate.wgsl` の `textureSample` がハードウェア sRGB → Linear デコードした値をスワップチェーンへ再合成する。
   - 既知の色見本（`surface`・`accent`・`on_accent`・`card_fill`・`disabled_fill`・`#4FD1C5` 等）を暗 `(0,0,0)`・中間 `#808080`・明 `(1,1,1)` 背景で比較し、直接描画と静的キャッシュの出力差が **±1/255 sRGB LSB 以内** であることを確認（`spatial_lens::gpu::color_pipeline_tests`）。
   - 従来の `#4FD1C5` が白っぽく見えていた主因はパイプラインの二重変換ではなく、sRGB 生値を変換せず Linear スロットに入れていたこと、および Primary ボタン文字に `text`（白）を載せていたこと（コントラスト比 `1.29:1`）であった。

## 明暗背景でのコントラスト比実測結果（`Theme::GATEWAY`）

8-bit `Color::packed()` → GPU 展開・透過合成・sRGB 出力基準（WCAG 2.1 相対輝度比、`grad = 0.94..1.06` の上下端でも全ペア 4.5:1 以上をテスト検証済み）。

| 組み合わせ（前景 / 背景） | 暗背景 `(0,0,0)` | 明背景 `(1,1,1)` | 基準 |
|:---|:---:|:---:|:---:|
| `text` / `surface`（濃い紺 `#212942`, α=0.96） | **13.36:1** | **8.77:1** | ≥ 4.5:1 |
| `muted` / `surface` | **9.06:1** | **5.95:1** | ≥ 4.5:1 |
| `danger` / `surface` | **7.36:1** | **4.83:1** | ≥ 4.5:1 |
| `text` / `card_fill`（α=0.98） | **11.11:1** | **9.14:1** | ≥ 4.5:1 |
| `muted` / `card_fill` | **7.53:1** | **6.20:1** | ≥ 4.5:1 |
| `on_accent` / `accent`（通常・`#4FD1C5`） | **8.20:1** | **8.20:1** | ≥ 4.5:1 |
| `on_accent` / `accent_hot`（ホバー） | **9.75:1** | **9.75:1** | ≥ 4.5:1 |
| `on_accent` / `accent_press`（押下） | **5.83:1** | **5.83:1** | ≥ 4.5:1 |
| `text` / `control_idle`（通常） | **8.14:1** | **8.14:1** | ≥ 4.5:1 |
| `text` / `control_hot`（ホバー） | **5.61:1** | **5.61:1** | ≥ 4.5:1 |
| `text` / `control_press`（押下） | **10.55:1** | **10.55:1** | ≥ 4.5:1 |
| `text` / `control_danger` | **8.85:1** | **8.85:1** | ≥ 4.5:1 |
| `focus_ring` / `surface`（非文字輪郭） | **11.20:1** | **7.35:1** | ≥ 3.0:1 |
| `focus_ring` / `control_idle`（非文字輪郭） | **6.82:1** | **6.82:1** | ≥ 3.0:1 |

- **状態の視覚的区別**: 通常（`accent` / `control_idle` + `outline`）、ホバー（`accent_hot` / `control_hot`）、押下（`accent_press` / `control_press`）、フォーカス（`focus_ring` + `border_2_dp`）、無効（`disabled_fill` + `disabled_text`・非ヒット）の 5 状態を `ui-core/tests/color_states.rs` および `ui_bridge::tests` で検証済み。
- **既存 UI の非変色**: `ColorRoles::DEFAULT` の既存フィールド値および `spatial_lens::glass` の全定数は不変とし、Spatial Lens / World UI の一括変色は行わない。

← [スライス計画書](../../memo/alchemy-gateway-slice-plan.md)
