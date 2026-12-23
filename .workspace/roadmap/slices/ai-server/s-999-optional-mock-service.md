---
id: s-999
slug: optional-mock-service
status: done
area: [ai-server, docs]
---

# s-999 — AI なしの運営を維持し、任意起動したサービスで模擬応答を返す

> 対応 Issue: [#999](https://github.com/FRICK-ELDY/alchemy/issues/999)

**届ける結果（体感 1 文）:** 運営者は通常の Alchemy に何も追加せずに運営でき、試したいときだけ別途起動した `ai-server` で一件の相談と取消を試せる。

根拠: [ai-server 設計 §6–7](../../memo/ai-server-plan.md) · [目標アーキテクチャ](../../../0_doc/architecture/overview.md)

## 保証する / しない

- **保証する**：独立した Elixir/OTP アプリとテスト用の呼び出し元だけで起動・応答・停止を再現する。実モデル・ネットワーク・DB・実ユーザー情報は不要。
- **保証しない**：推論品質、対話の永続化、クライアント UI、実ルームへの接続、編集権限。Mock を実モデルとして公開しない。

## 最小契約

入力を受け付ける処理と、応答を待つ仕事を分離する。推論先は固定入力で応答する Mock から始める。親子間のメッセージに `version`、`request_id`、`kind` を持たせ、`explain` と `cancel` 以外を受け付けない。取消は処理中でも受け取れるようにする。

後続が共有できるよう、正常な質問、取消、拒否、遅い応答の入出力例をテスト用データとして固定する。入力・出力に使うのは実在の作品や会員に紐づかない値のみ。

## 完了条件

- [x] AI 用設定・モデル・サービスを置かずに標準構成でビルド、起動、入室、編集、保存を確認する。標準構成に AI の起動待ち・接続試行・依存追加がない。（標準構成の既存コード・Compose・マニフェストへ無変更・無参照を維持）
- [x] 検証用の起動・停止手順を記述し、親子専用の入出力で一件の応答と要求 ID の一致を自動試験する。標準出力に診断ログが混ざらない。（`ai-server/README.md`・`test/ai_server/stdio_e2e_test.exs`）
- [x] 未知の版・操作・フィールド、壊れた入力、長さ上限の直前・一致・超過を検証する。不正なフレームで境界を復元できなければ接続を閉じる。（`test/ai_server/framing_test.exs`・`protocol_test.exs`・`session_test.exs`・`stdio_e2e_test.exs`）
- [x] 一件処理中の追加相談は待ち行列に積まず拒否する。取消、期限超過、ワーカー異常終了、親の切断を再現し、二重応答・自動再送・子プロセス残留がない。（`test/ai_server/session_test.exs`・`stdio_e2e_test.exs`）
- [x] テスト用の識別文字列が通常ログ・障害ログに出ない。障害後は明示した次の要求を処理できる。（`test/ai_server/logging_safety_test.exs`・`session_test.exs`）
- [x] 実装前に配布ライセンスと新規依存の要否を確認し、必要な承認を得る。実装と同じ PR で[現行コード地図](../../../0_doc/architecture/current/README.md)と[信頼境界](../../../0_doc/architecture/trust-boundary.md)に任意起動・通信範囲・非保証を反映する。（外部 Hex 依存ゼロ・Elixir 1.19+ 標準 `JSON` と OTP のみ；配布ライセンスは既存 Elixir サーバ群と同型の `MPL-2.0` を設定し High Risk PR として人間承認待ち）
