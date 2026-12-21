---
id: s-944
slug: client-clippy-all-targets-gate
status: planned
area: [client, host, ci]
---

# s-944 — client clippy の `--all-targets` ゲート化とテスト警告 45 件解消（評価 W5）

> 対応 Issue: [#944](https://github.com/FRICK-ELDY/alchemy/issues/944) · 起点: [improvement-plan-2026-12-22.md](../../../0_doc/evaluation/improvement-plan-2026-12-22.md)（P1-3 / W5）

**届ける結果（体感 1 文）:** `client` ワークスペースのテストコードも本番コードと同じ clippy ゲート（`--all-targets -D warnings`）で継続検査されるようになり、テスト外出し時の未使用 import や警告の蓄積が機械的に防がれる。

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `client` ワークスペース（`client` テストバイナリ 43 件・`host-server` 2 件の計 45 件）の clippy エラーをテスト削除や lint 緩和なしに解消する | テストケースの削除・`#[ignore]` 化・グローバルな `allow(...)` 追加による回避（`guardrails.mdc` で禁止） |
| `.github/workflows/rust-ci.yml` と `.scripts/ci.sh` の client clippy に `--all-targets` を追加し、`wt-gateway` と検査基準を揃える | テストファイル自体の 500 行以下化（別スコープ） |

## 対象ファイル

- `.github/workflows/rust-ci.yml`
- `.scripts/ci.sh`
- `client/app/src/scene/tests.rs`、`client/app/src/spatial_lens/extract/tests.rs`、`client/app/src/prefs/laser.rs`、`client/host-server/src/edit/tests.rs` ほかテスト対象ファイル

## 完了条件

- [ ] `cargo clippy --manifest-path client/Cargo.toml --workspace --all-targets -- -D warnings` がエラー 0 件で通過する
- [ ] `.github/workflows/rust-ci.yml` と `.scripts/ci.sh` に `--all-targets` が追加されている
- [ ] `cargo test --manifest-path client/Cargo.toml --workspace` の既存テストがすべて緑である
- [ ] 完了 PR で本スライスの `status` を `done` にし、PR 本文に `Closes #944` を記載する
