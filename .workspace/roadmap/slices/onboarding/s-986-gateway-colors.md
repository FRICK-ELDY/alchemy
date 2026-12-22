---
id: s-986
slug: gateway-colors
status: planned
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

- [ ] 色見本を用いた sRGB / Linear・透過合成の検証テストを追加し、デザイン指定値と出力値の変換規約を明確化する
- [ ] `ui-core` の `Theme` / `ColorRoles` に `on_accent` 等の役割トークンを追加し、Primary ボタン等の文字コントラストを改善する
- [ ] 通常・押下・フォーカス・無効が視覚的に判別でき、明暗背景でのコントラスト比実測結果を記録する
- [ ] 変更ファイルが 500 行以下ルールを満たし、`cargo fmt`・`clippy --all-targets -D warnings`・関連テストが通る。完了 PR で `status: done`・`Closes #986`

## 主変更境界

- `client/ui-core/src/{color,theme,builder/controls}.rs`
- Dash 静的キャッシュおよび直接描画経路

← [スライス計画書](../../memo/alchemy-gateway-slice-plan.md)
