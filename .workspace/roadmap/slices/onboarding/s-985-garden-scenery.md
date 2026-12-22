---
id: s-985
slug: garden-scenery
status: planned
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

- [ ] 空の階調・遠景・粒子を非同期準備・転送上限付きで描画し、低負荷／動きを減らす設定で静的な最小版へ切り替えられる
- [ ] 素材欠落・読み込み中の入室でクラッシュや最小版の破綻がないことをテストで固定する
- [ ] 初回・操作中・装飾後の CPU/GPU 時間とメモリ増分を同条件で計測し、予算内に収まること（超過時は装飾を落として再評価）を記録する
- [ ] 変更ファイルが 500 行以下ルールを満たし、`cargo fmt`・`clippy --all-targets -D warnings`・関連テストが通る。完了 PR で `status: done`・`Closes #985`

## 主変更境界

- `client/app/src/gateway_scene/`
- 同梱素材・品質設定との連携

← [スライス計画書](../../memo/alchemy-gateway-slice-plan.md) · 前: [s-984](s-984-garden-handoff.md) / [s-987](s-987-gateway-preferences.md)
