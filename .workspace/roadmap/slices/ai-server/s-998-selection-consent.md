---
id: s-998
slug: selection-consent
status: done
area: [client, ai-server, docs]
surface: [desktop]
depends_on: [s-999]
---

# s-998 — 選択した箱の送信範囲を確認し、いつでも連携を切れる

> 対応 Issue: [#998](https://github.com/FRICK-ELDY/alchemy/issues/998)

**届ける結果（体感 1 文）:** 本人だけの検証用ルームで、どの箱の何を妖精に伝えるのかを送信前に確認でき、連携を切ればそのまま手作業に戻れる。

根拠: [ai-server 設計 §3・§6–7](../../memo/ai-server-plan.md) · 前提: [任意起動と Mock](s-999-optional-mock-service.md)

## 保証する / しない

- **保証する**：連携のない標準配布と、既定オフの検証用配布を分ける。後者でも運営・所有者・本人の許可を個別に確認し、送信先は同一端末の Mock に限定する。
- **保証しない**：共有ルームの同意集約、自由入力、音声、実モデルによる説明、編集。既に渡した情報を撤回によって未送信に戻すこと。

## 対象と寿命

運営・所有者・本人が同一の専用試験環境で、本人以外が入れないルームと自作の試験用の箱に限る。運営設定と対象ワールドの許可を信頼できる設定に紐付ける。人数、オブジェクト名、モデルの指示は許可の根拠にしない。

クライアントが送信前に、定型質問、形状、Collider、有効な剛体の範囲（自身・親・なし・不明）を確認用に表示する。確認した値と送信する値は同じスナップショットから作る。対象変更時は新しい確認を求める。

## 完了条件

- [x] 標準配布には専用 UI・AI 子プロセス・モデルがない。検証用配布でも起動直後、[錬成の庭](../../memo/alchemy-gateway-plan.md)、未入室、本人の同意前は AI の起動・送信がゼロ。（`client/app/Cargo.toml` の `ai-experimental` feature 分離、`default = []` で完全除外；`ai_consent::tests::gates_and_wire::default_off_and_zero_spawn_in_boot_garden_out_of_room_before_consent`）
- [x] 三者の一つずつを拒否・未設定・確認不能にし、専用ルームでない場合、対象の由来が不明な場合も含め、連携開始と送信が成立しないことを試験する。（`ai_consent::tests::gates_and_wire::three_party_permissions_room_exclusivity_and_provenance_fail_closed`）
- [x] 全許可時の Mock の受信内容を許可項目と照合する。親子の名称、他の Slot、運営・会員・ルームの ID、資格情報、会話・音声、アセット URI を含まない。（`ai_consent::tests::wire_tests::mock_payload_matches_confirmation_snapshot_and_omits_all_forbidden_fields`）
- [x] 確認後の対象変更は送信を止める。送信後の選択 A → B → A、対象変更、同意撤回と再同意、退出と再入室、運営・会員切替で遅い応答を表示しない。（`ai_consent::tests::lifecycle_and_process` 各テスト）
- [x] オフにすると次の送信を止め、実行中の要求を取り消し、子プロセスを回収する。停止失敗や応答待ちで通常の操作を止めない。（`ai_consent::tests::lifecycle_and_process::{turning_off_stops_future_sends_cancels_in_flight_and_reaps_child,non_blocking_shutdown_even_when_child_ignores_eof_or_stalls}`）
- [x] [Client 保証表](../../../0_doc/architecture/client.md)・[現行コード地図](../../../0_doc/architecture/current/README.md)・[信頼境界](../../../0_doc/architecture/trust-boundary.md)に対象の制約と同意の寿命を実装と同時に反映する。（`client.md`・`trust-boundary.md`・`current/02_runtime_flows.md`・`current/10_client_app.md` を更新）
