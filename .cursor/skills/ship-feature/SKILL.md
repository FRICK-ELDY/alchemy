---
name: ship-feature
description: >-
  Implements a feature through isolated review, Ready PR creation via gh, and
  CI fix loops. Use when the user asks to implement something through PR,
  ship a change, open a pull request after coding, or follow pr-workflow.
---

# Ship Feature（Plan合意→実装→レビュー→Ready PR→CI）

正本契約: [`.cursor/rules/pr-workflow.mdc`](../../rules/pr-workflow.mdc)

## トリガー

次のいずれかを出荷指示とみなす（追加の「commit して」「PR して」は不要）:

- 「〜を実装して」「〜を直して」「〜を追加して」かつ完了物がコード変更
- 「PR まで」「出荷」「pr-workflow で」「これで実装して」「合意どおり出荷」

Ask モードや「方針だけ」「レビューだけ」は出荷しない。

## Phase 0 — Plan 合意

完了条件（スコープ・保証/非保証）が未合意なら実装・PR に進まず Plan へ切り替える。
roadmap / improvement-plan 等に完了条件があり分岐が1つで、出荷トリガーが出ているときだけ省略可。

## Phase 1 — 実装

1. [`implementation.mdc`](../../rules/implementation.mdc) と [`guardrails.mdc`](../../rules/guardrails.mdc) に従う
2. Elixir を触ったらコミット前に `mix format`
3. 新規依存は人に回して停止

## Phase 2 — レビューループ（最大 4 回）

自己レビュー禁止。毎回 `Task` で**新しい**レビューサブエージェントを起動する。

### サブエージェントへのプロンプト要件

- `.cursor/rules/code-review.mdc` を読んで従うこと
- 修正コードは書かない・指摘のみ
- `git status` と `git diff` / `git diff --staged`、必要なら `git diff main...HEAD` で差分取得
- 出力は 🔴 / 🟡 フォーマット厳守

### 親エージェントの扱い

| 指摘 | 対応 |
|:---|:---|
| 🔴 | 修正必須。直してから次のレビュー周回 |
| 🟡（1〜2 回目） | **原則取り込む**。直してから次のレビュー周回へ。スコープ外・コスト不相応など正当理由があるときだけスキップ可（完了報告に理由必須） |
| 🟡（3 回目以降） | この PR では追わない。設計・保守性・性能・安全性に明確な価値があるものだけフォローアップ Issue を起票する（**`agent-ready` ラベルは付けない**）。些細な指摘はスキップ理由を完了報告に残すのみ |
| 質問のみ・🔴 なし | 必要ならユーザーに確認。ブロッカーでなければ Phase 3 へ |

- **通過条件**: 最新レビューで 🔴 が 0 件であり、かつ 1〜2 回目で出た 🟡 をすべて修正済み（次のレビュー周回で確認済み）または正当理由でスキップ記録済みであれば Phase 3 へ進む（3 回目以降で 🔴 が 0 件になった場合は、残る 🟡 のスキップ理由またはフォローアップ Issue を記録したうえで追加レビューなしで Phase 3 へ進む）
- **早期停止**: 2 回目以降で **🔴 が 1 件以上残っており、かつ前回より減っていない**（横ばい・増加）なら、上限を待たず停止し、残件をまとめてユーザーに返す（PR は作らず、対象 Issue があれば `needs-human` ラベルと理由を付与）
- 4 回終了時点で 🔴 が残る → 残件をまとめてユーザーに返し、PR は作らない（対象 Issue があれば `needs-human` ラベルと理由を付与）

## Phase 3 — ブランチ・commit・Ready PR

ユーザー規則の commit / PR 手順に従う（HEREDOC、hooks 尊重、force-push 禁止）。

1. 必要なら機能ブランチを作成（未作成なら）
2. 関連ファイルを stage → commit
3. `git push -u origin HEAD`
4. **Ready for review** で作成（`--draft` を付けない）。タイトル・本文は日本語（[`pr-japanese.mdc`](../../rules/pr-japanese.mdc)）:

```powershell
gh pr create --title "日本語のタイトル" --body "$( @'
## 概要
- …

## architecture/ 更新
- [ ] 本 PR で `architecture/`（保証表・信頼境界・`current/`）を更新した
- [ ] 更新不要（理由: ）

> 構成・接続・保証・脅威防御が変わる場合は `.workspace/0_doc/architecture/current/README.md` の更新先に従い、コードと同じ PR で正本を更新する。ワイヤ／権限／永続化境界は `.workspace/0_doc/architecture/trust-boundary.md` も確認する。

## テスト計画
- [ ] …
'@ )"
```

本文は [`.github/pull_request_template.md`](../../../.github/pull_request_template.md) / [`pr-japanese.mdc`](../../rules/pr-japanese.mdc) と同型（`architecture/` 欄必須）。

## Phase 4 — CI 回収

1. `gh pr checks`（または `gh pr checks --watch`）で状態確認
2. 失敗時はログを読み、本 PR 範囲で修正 → 検証 → commit → push（**最大 3 回**。3 回で緑にならなければ停止して人に返す。対象 Issue があれば `needs-human` ラベルと理由を付与）
3. 単発の原因切り分けに `ci-investigator` サブエージェントを使ってよい
4. 継続トリアージには `autopilot` スキルの方針（conflict → comments → CI）を使ってよい
5. **リスク分類に従い終了**:
   - **High Risk**（`protocol/`、`auth-server/`、暗号・署名まわり、`Cargo.toml` / `mix.exs` 等の依存変更、`.github/workflows/`、`.cursor/rules/`、`.cursor/skills/` を含む変更）：自動 merge せず、PR URL と「merge-ready（High Risk・人間承認待ち）」を報告して終了
   - **Low Risk**（上記を含まない変更）：🔴 ゼロかつ required CI 緑を確認のうえ `gh pr merge --auto --squash` を実行し、PR URL と自動マージ予約／完了状態を報告して終了

### CI でやってはいけないこと

- workflow / 品質ゲート緩和
- テスト削除・無効化で緑化
- 無関係な広いリファクタ

解けない・3 回超過・本変更外・guardrails 抵触なら停止して人に返す（対象 Issue があれば `needs-human` ラベルと理由を付与）。

## 完了報告（必須）

- PR URL
- レビュー周回数と 🔴 解消の有無（🟡 をスキップしたなら理由、フォローアップ Issue を起票したなら URL）
- CI 最終状態（green / 残失敗と理由）
