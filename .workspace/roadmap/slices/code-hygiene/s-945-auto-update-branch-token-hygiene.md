---
id: s-945
slug: auto-update-branch-token-hygiene
status: planned
area: [ci]
---

# s-945 — `Auto update PR branches` の常時失敗解消（評価 W11）

> 対応 Issue: [#945](https://github.com/FRICK-ELDY/alchemy/issues/945) · 起点: [improvement-plan-2026-12-22.md](../../../0_doc/evaluation/improvement-plan-2026-12-22.md)（P1-4 / W11）

**届ける結果（体感 1 文）:** `UPDATE_BRANCH_TOKEN` 未設定時に `main` への push ごとに赤い ✗ が量産されなくなり、本来の製品 CI の失敗が埋もれなくなる。

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| リポジトリ Secrets に `UPDATE_BRANCH_TOKEN` が設定されている場合は従来どおり BEHIND な auto-merge PR を自動更新する | トークン値をリポジトリやログに出すこと（`guardrails.mdc` で禁止。Secrets 登録自体は人の作業） |
| トークン未設定時は `main` push ごとに failure にせず skip（neutral）とし、未設定の検知は `daily-deps-audit.yml` 等の日次ジョブで 1 日 1 回だけ警告する運用へ切り替える | 製品 CI（`ci-gate` / Rust / World / Protocol 等）のゲート緩和 |

## 対象ファイル

- `.github/workflows/auto-update-branch.yml`
- `.github/workflows/daily-deps-audit.yml`（日次警告を載せる場合）

## 完了条件

- [ ] `UPDATE_BRANCH_TOKEN` 未設定環境で `main` push しても `Auto update PR branches` が failure を量産しない（skip/neutral）
- [ ] トークン設定時は自動更新が従来どおり動作し、未設定は日次で観測可能である
- [ ] `.github/workflows/` の変更のため High Risk として人間レビューを経てマージする
- [ ] 完了 PR で本スライスの `status` を `done` にし、PR 本文に `Closes #945` を記載する
