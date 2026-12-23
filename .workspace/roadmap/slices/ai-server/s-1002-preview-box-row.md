---
id: s-1002
slug: preview-box-row
status: done
area: [client, ai-server, ai-inference, host, docs]
surface: [desktop]
depends_on: [s-1001]
---

# s-1002 — 赤い箱を三つ並べる案を手元で確認し、承認した場合だけ反映する

> 対応 Issue: [#1002](https://github.com/FRICK-ELDY/alchemy/issues/1002)

**届ける結果（体感 1 文）:** 妖精が提案した赤い箱三つの並びを実際の配置場所で見比べ、破棄するか採用するかを自分で決め、採用後は AI なしで手直しできる。

根拠: [ai-server 設計 §9](../../memo/ai-server-plan.md) · 前提: [箱の説明](s-1001-explain-selected-box.md)

## 保証する / しない

- **保証する**：本人専用の検証用ルームで、明示的に選んだ配置相談だけが案を返す。承認前は本人にしか見えず、承認後も通常の編集権限とホストの受理が必要。
- **保証しない**：AI による直接編集、任意のコード・Formula・外部素材の生成、既存オブジェクトの変更や削除。送信済み操作の自動取消、複数提案の一括 Undo、自動保存。

## 案を世界に反映する境界

1. 本人が配置の基準点を指定する。送信するのは確認済みの定型依頼だけ。位置やルーム情報は手元に残す。
2. 説明とは別の操作種別を追加し、箱・赤・三個・許可範囲内の間隔だけを受け付ける。位置計算と標準部品の構築はクライアントの通常の機能が行う。
3. 検証済みの同じ配置データをプレビューと承認後の提案に使う。再生成や基準点の変更は以前の承認を無効にする。
4. 明示承認後に本人の通常の編集経路から、三つの箱を含む一つの `EditSpawnPrefab` を提案する。既存の上限や検証を満たせない場合は拒否し、複数回の生成で代替しない。

## 完了条件

- [x] 未知の項目、個数・色・形状の不一致、非有限値、間隔超過、任意の ID・URI・コード・編集 Op を拒否する。説明用の応答では配置案を開けない。（`ai-inference/src/protocol/schema.rs`、`ai-server/lib/ai_server/{protocol,backend/rust_port}.ex`、`client/app/src/ai_consent/{wire,box_row,response}.rs` + `wire_rejects_invalid_box_row_responses_and_explain_cannot_open_preview` / `protocol_test.exs` / `rust_port_test.exs`）
- [x] プレビュー中と破棄後に共有シーン・当たり判定・Undo 履歴・保存内容が変わらず、編集要求がゼロであることを試験する。（`client/app/src/ai_consent/tests/preview_box_row.rs` の `preview_and_discard_cause_zero_scene_physics_undo_save_or_edit_side_effects`）
- [x] 連携停止、退出、入室世代・対象の版・権限の変更では古い案を適用できない。二重クリックでも同じ案から二件の提案を発行しない。（`client/app/src/ai_consent/box_row_flow.rs` + `stale_preview_invalidation_and_double_click_guard`）
- [x] [ホストの Prefab 生成](../../../../client/host-server/src/edit/prefab.rs)と通常の署名・権限・保護ロック・必要な素材検証を通す。拒否時に一部の箱だけが残らない。応答不明時は自動再送せず、確定結果を同期してから案内する。（`client/host-server/src/edit/box_row_prefab_tests.rs` + `host_reject_and_unknown_outcome_do_not_auto_retry_and_reconcile_on_sync`）
- [x] 原点以外の配置基準点を指定し、ホスト受理後の三つの箱のワールド座標・相対配置・色・形が承認時のプレビューと一致する。明示保存後に AI なしのクライアントで開き直し、手動で一つを編集できる。（`non_origin_anchor_preview_matches_spawn_prefab_and_manual_edit_after_save_without_ai` + `host_accepts_s1002_box_row_prefab_with_exact_world_positions_and_rejects_atomically`）
- [x] [現行コード地図](../../../0_doc/architecture/current/README.md)・[Client 保証表](../../../0_doc/architecture/client.md)・[信頼境界](../../../0_doc/architecture/trust-boundary.md)に、提案と確定の区別を実装と同時に反映する。（`client.md` / `trust-boundary.md` / `current/02_runtime_flows.md` / `current/10_client_app.md` 更新済み）
