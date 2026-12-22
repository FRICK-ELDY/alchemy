# Roadmap

縦スライスの運用ルールと入口。**採番・担当・優先度は Issue、仕様・完了条件・進捗はスライス、現行の保証はアーキテクチャ文書**を正本とする。

## 目次

- [GitHub Issues](https://github.com/FRICK-ELDY/alchemy/issues) — 起票・担当・優先度・議論。Issue の開閉だけでスライスの進捗を判断しない。
- [スライス文書](slices/) — 保証する／しない、完了条件、進捗。
- [旧進捗目次（移行前のスナップショット）](https://github.com/FRICK-ELDY/alchemy/blob/fe21e1a8eb09e415225d44b42579f4f65c20ece6/.workspace/roadmap/README.md#目次) — 旧称や履歴の参照用。現在の進捗は個別文書を参照。

## 管理ルール

### 起票と担当

1. **新規スライスは、1 スライス = このリポジトリの 1 GitHub Issue = 1 Markdown。** 他のスライスに紐づいていない、開いている該当 Issue があれば再利用し、なければ起票する。Issue 番号をそのまま `s-<番号>` に使い、別の連番は管理しない。すべての Issue や PR をスライスにする必要はない。
2. **届ける体験で主担当領域を一つ選ぶ。** 例: `voice-safety`（音声・通報）、`onboarding`（接続・入室）、`world-editing`（空間編集）。どの領域に置くかは、どのコードを最も多く変更するかではなく、誰が体験全体の完了を見届けるかで決める。Issue の担当者が取りまとめ、`area` に記載した実装領域のうち、実際に変える境界の担当へレビューを依頼する。
3. **`slices/<主担当領域>/s-<番号>-<slug>.md` に置く。** `slug` は kebab-case。例えば Issue `#1234` なら `slices/voice-safety/s-1234-report-latency.md`、見出しは `# s-1234 — 通報時の待ち時間を減らす`、機能ブランチは `feat/s-1234-report-latency`。分割 PR では同じ ID の後に作業を表す接尾辞を付けて区別できる。発行後の ID と文書パスは維持する。

### スライスに書くこと

新規文書の先頭には次の形式でメタデータを置き、その下に見出しと対応 Issue へのリンクを置く。`surface`・`depends_on`・`retires` は必要なときだけ指定し、既存・新規どちらのスライス ID も依存先にできる。既存の実装系統を引退させるスライス、または新旧並走を開始するスライスでは `retires`（対象系統名または引退スライス ID の非空リスト）を指定し、本文に引退条件と目標レビュー期日を明記する。新規文書から既存スライスへは `../xNNNN-slug.md`、アーキテクチャ文書へは `../../../0_doc/architecture/` からの相対リンクを使う。

```yaml
---
id: s-1234
slug: report-latency
status: planned
area: [client, world, relay, ci]
surface: [desktop, vr]
depends_on: [x0154]
retires: [legacy-subsystem-name] # 任意: 引退対象や引退スライス ID（空配列不可）
---
```

本文には **届ける結果（体感 1 文）／保証する・しない／検証可能な完了条件**を記載する。複数段階なら Phase、再現に必要なら起動・検証手順も同じ文書に置く。`area` は実装上の影響範囲で、複数可。フォルダは主担当領域なので、両者を一致させる必要はない。

### 進捗と完了

- 進捗はスライスの `status`（`planned` / `active` / `done` / `deferred`）だけを更新する。必要な場合は同じファイル内で Phase の状態を記録する。この README・親計画書・Issue ラベルに進捗を転記しない。親計画書は目的・設計判断・公開条件を持ち、計測結果などはスライス側を参照する。
- 中間 PR の本文では `Refs #1234` などで Issue を参照する。本文・コミットメッセージで自動クローズのキーワードを使わず、GitHub の Development 欄でも自動クローズする関連付けはしない。完了条件を満たす最後のデフォルトブランチ向け PR で `status: done` にし、本文に `Closes #1234` を記載する。延期は `deferred` とし、完了扱いで Issue を閉じない。
- 一覧が必要になったらスライスから生成する。手書きの進捗表や、生成した一覧はコミットしない。
- **既存の `xNNNN` は ID・ファイルパス・参照を維持する。** 進行中でも Issue の後付けは必須にしない。旧スライスに記載された目次への登録・状態同期は廃止し、進捗は個別文書だけで更新する。

### コードと文書の整合

実装済みの構成・接続・保証が変わる場合は、[現行コード地図の更新先](../0_doc/architecture/current/README.md#この地図を更新するとき)に従う。変更に該当する正本の更新をスライスの完了条件に含め、コードと同じ PR で反映する。目次からのリンク追加だけのためにこの README を変更する必要はない。

## 関連

- [ローカル CI](ci.md) · [リポジトリ入口・起動手順](../../README.md)
- [品質本線（Scene Store × Sim Arena）](scene_store_sim_arena.md) · [規模本線（Spatial Interest）](spatial_interest.md)
- [体験本線（体感・編集）](feel_edit_experience.md) · [Dash 単一空間板](dash_single_board_plan.md) · [Dash UI 土台](dash_ui_foundation.md)
- [Resonite 風 Box Phase1](memo/resonite-like-procedural-box-plan.md) · [第2波（資産 Slot 階層）](memo/resonite-like-slot-hierarchy-plan.md) · [設計図](memo/resonite-like-procedural-box-design.md)
- [ユーザーフォント](user_font_plan.md) · [Web Surface](web_surface_plan.md)
- [音声通話・未成年保護](Protection_of_Minors_in_Calling_Services.md) · [インベントリ](inventory-ladder.md) · [assets VCS 設計たたき台](../0_doc/architecture/assets-vcs-draft.md)
- [目標アーキテクチャ](../0_doc/architecture/overview.md) · [現行コード地図](../0_doc/architecture/current/README.md)
- 履歴: [旧品質本線](archive/2026-11-27/) · [2026-11-04 優先度バックログ](backlog-priority-2026-11-04.md) · [x006a 入力仕様](x006a-zenohex-intro-spec.md)
