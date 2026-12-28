---
id: s-1243
slug: ci-coverage-and-locked-release-builds
status: planned
area: [ci, client, ai-inference]
---

# s-1243 — CI の対象を広げ、配布ビルドを固定する

> 対応 Issue: [#1243](https://github.com/FRICK-ELDY/alchemy/issues/1243)  
> 親計画: [tech-fit-hardening-plan.md](../../memo/tech-fit-hardening-plan.md)

**届ける結果（体感 1 文）:** 周辺のコンポーネントも壊れたらすぐに分かり、配布物が同じ依存で再現できる。

## 背景

- `ai-server`、`ai-inference`、`tools/unity-alchemy-exporter`、`rapier` feature が CI の対象外である。
- `.scripts/pack-windows-zip.ps1` と world-server・assets-server の Dockerfile は `--locked` なしでビルドする。
- `client/Cargo.toml` に `[profile.release]` がない。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 対象外だったコンポーネントを CI で検査する | 実モデルを使った推論の CI 実行 |
| `ai-inference` は s-1240 の後も残る前提で CI に加える | s-1240 で引退予定の `ai-server` の CI 追加 |
| 配布ビルドと Docker ビルドを `--locked` にする | — |
| リリースプロファイルを計測に基づいて決める | — |

## 完了条件

- [ ] `ai-inference`・`tools/unity-alchemy-exporter`・`rapier` feature の CI ジョブが追加される
- [ ] [ci.md](../../ci.md) を更新する
- [ ] 配布ビルドと Docker ビルドが `--locked` になる
- [ ] リリースプロファイルの設定と根拠を記録する
- [ ] 追加した CI ジョブが緑

## 主変更境界

- `.github/workflows/`
- `.scripts/pack-windows-zip.ps1`
- `world-server/Dockerfile`
- `assets-server/Dockerfile`
- `client/Cargo.toml`

← [親計画](../../memo/tech-fit-hardening-plan.md) · [目次](../../README.md)
