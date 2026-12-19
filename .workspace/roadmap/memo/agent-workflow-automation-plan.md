# AI 開発ワークフロー自動化・並列化メモ

* **種別**: `memo/` 作業メモ（**正本ではない**）
* **関連正本**: [`roadmap/README.md`](../README.md)、[`.cursor/rules/pr-workflow.mdc`](../../../.cursor/rules/pr-workflow.mdc)、[`.cursor/skills/ship-feature/SKILL.md`](../../../.cursor/skills/ship-feature/SKILL.md)
* **作成日**: 2026-12-19
* **目的**: 「1 スライス依頼 → 手動マージ → 次を聞く」の人間ボトルネック（直列ループ）を解消し、人間の役割を「何を作るかの決定・高リスク承認・実機確認・外部フィードバック投入」へ移行する。
* **運用**: 自動パイプラインが定常稼働し、関連ルールへ反映し終えた時点で本メモを削除する。

---

## 決定事項（前提）

- **GitHub Projects は使わない**（二重管理を防ぐため）
- **進捗・依存の正本**: スライス文書（`.workspace/roadmap/slices/**/*.md`）の frontmatter（`status`, `depends_on`, `area`）に一本化する
- **投入の許可**: GitHub Issue のラベル（例: `agent-ready`）を**人間のみ**が貼る（進捗は転記しない）
- **一覧・可視化**: 必要時に frontmatter からスクリプトでその場生成する（生成物はコミットしない）
- **停止・エスカレーション**: 自動解決不能・高リスク該当時は `needs-human` ラベルを貼って停止する

---

## やること一覧

### 段階 1: 手動直列のボトルネック解消（土台）

- [x] **自動マージのリスク分類化**: `.cursor/rules/pr-workflow.mdc` と `ship-feature` の「自動マージ一律禁止」を改定し、変更パスで Low Risk / High Risk を分ける
  - **High Risk（人間承認必須）**: `protocol/`、`auth-server/`、暗号・署名まわり、`Cargo.toml` / `mix.exs` 等の依存変更、`.github/workflows/`、`.cursor/rules/`、`.cursor/skills/`
  - **Low Risk（条件付き自動マージ）**: 上記以外で required CI 全緑・レビュー 🔴 ゼロ（`gh pr merge --auto --squash`。非対話環境では Ruleset が squash 限定でも `--squash` の明示が必須であることを #817 で確認済み）
- [x] **集約 CI ゲート (`ci-gate`) 作成**: `.github/workflows/ci-gate.yml` を追加し、PR 系 14 ワークフローを `workflow_call` 化し、`docs.yml` の build を `docs-build.yml`（`workflow_call`・読み取りのみ）へ分離（`pull_request` / `merge_group` 両対応、同名 `test` ジョブ 6 件に一意 `name:` 付与）
- [x] **GitHub Auto-merge 有効化**: Allow auto-merge ON、Ruleset `Branch`（Active・対象 `~DEFAULT_BRANCH`・必須チェック `ci-gate` 1 本・Required approvals `0`・Require branches up to date ON・Squash のみ）を設定済み（2026-12-19 確認）
- [ ] **Merge Queue**: 個人アカウントのリポジトリでは Ruleset に項目が出ないため見送り。Organization 移管後に検討（`ci-gate` は `merge_group` 対応済み）
- [x] **スライス一覧・着火可能判定スクリプト作成**: `.scripts/slice-queue.ps1`（読み取り専用）。`-Mode stats | list | ready`。旧スライス 347 本への frontmatter（`status: done`）付与および `s-700` の `active` 統一まで完了し、全 389 本が解析可能
- [x] **`git worktree` 並列運用の試行**: `.scripts/wt.ps1`（#819）を追加し、2 並列 worktree からの同時 PR → `ci-gate` → 自動マージを確認済み

### 段階 2: ディスパッチ〜マージ〜次着火の自動化

- [x] **実行方式の選定**: ローカル `git worktree` ＋ 純 Rust 製ローカル CLI（`D:\github\frick\slice-orchestrator`、`std` のみ・Node/Python 不使用、`cargo install` 済み）に決定
- [x] **ラベル＆疑似 Merge Queue**: GitHub ラベル `agent-ready` / `needs-human` を作成し、`.scripts/pr-queue-pump.ps1`（#822）および `slice-orchestrator pump` で `BEHIND` な Auto-merge PR 最古 1 件の自動追従を実装
- [x] **DAG スケジューラ実装**: `slice-orchestrator plan`（`--require-label agent-ready` 指定時は `agent-ready` を必須とし、かつ `status: planned` かつ `depends_on` 全完了・`area` 非衝突を最大 N 件抽出。既定の `watch` は `agent-ready` 必須）
- [x] **並列ワーカー起動**: `slice-orchestrator dispatch`（`dry-run` / `open-ide` / `headless` 対応。`headless` は異常終了時に Issue へ `needs-human` と理由を自動付与）
- [x] **完了フック配線**: `slice-orchestrator watch`（`main` 同期 → `pump` → 稼働 worktree 数・日次上限 `--daily-cap` 確認 → 次スライス自動着火の監視ループ）

### 段階 3: 暴走防止・品質ゲート・意思決定の外向き化

- [x] **テキストレビュー上限の縮小**: `pr-workflow.mdc` / `ship-feature` のレビュー上限を 10 回 → **最大 4 回**へ見直し（1〜2 回目は 🔴＋🟡、3 回目以降は 🔴 のみ修正し有用な 🟡 は `agent-ready` なしで別 Issue 化。2 回目以降で 🔴 残存かつ前回比非減少なら早期停止して `needs-human`）
- [x] **サーキットブレーカー導入**:
  - [x] CI 修正リトライ上限: 最大 3 回（`pr-workflow.mdc` / `ship-feature` 反映済み。超過時は `needs-human` で停止）
  - [x] 同時並列数・日次着火上限: `slice-orchestrator watch` の `--max`（既定 2）・`--daily-cap`（既定 15、JST 基準で `<wt-root>/.slice-orchestrator-daily.txt` に永続化）で制御
  - [x] トークン予算の運用ルール: 個人 Ultra プランは使用率取得 API 非提供のため、朝の 15 分ルーチンで Grok Models 使用率を目視確認し、90% に近づいたら `slice-orchestrator pause` で新規着火を停止（解除は `resume`）
- [x] **頻出指摘の CI 機械化＆レビュー学習ログ**:
  - `.scripts/check-pr-hygiene.sh` を追加し、`ci-gate.yml` の `pr_hygiene` ジョブとして常時実行（PR 本文 `architecture/` 欄チェック、スライス frontmatter 検証、ライセンス境界検証、ソースファイル肥大化ガード。`PROTOCOL_PIN` 異版互換は既存の `protocol-ci.yml` `render-frame-pin-compat` で運用中）
  - `.cursor/rules/review-lessons.mdc` を新設し、`implementation.mdc` と `code-review.mdc` から参照（CI へ機械化できた項目は卒業させる運用）
- [x] **入力源の外向き化（第 1 弾: Issue Form）**: `.github/ISSUE_TEMPLATE/` に `bug_report.yml`（不具合報告）と `ux_feedback.yml`（体験フィードバック）を追加し、空白 Issue を禁止（`blank_issues_enabled: false`）。自動付与ラベルは `feedback` / `needs-triage` のみ。`agent-ready` は人間がトリアージ後に付与する（外部本文をそのままエージェントへ渡さない）
  - [ ] 第 2 弾（保留）: Discord Webhook によるフィードバック中継
  - [ ] 基準の切り替え: `agent-ready` の積み基準を「内部リファクタ」から「初見ユーザーが詰まった箇所・体験指標」へ移行する（テスター運用が回ってから判断）
- [x] **人間の日次ルーチン固定**:
  - **朝（15 分）**: `needs-human` と `needs-triage` の確認、High Risk PR の承認、当日の `agent-ready` 付与（3〜5 本）
  - **日中**: 実装は工場に任せ、外部発信やテスター対応
  - **夜（15 分）**: 成果物を実機（Windows / Linux / VR / Web Guest）で触り、課題を Issue 化
