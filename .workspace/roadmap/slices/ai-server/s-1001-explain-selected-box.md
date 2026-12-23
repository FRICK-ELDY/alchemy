---
id: s-1001
slug: explain-selected-box
status: done
area: [client, ai-server, ai-inference, docs]
surface: [desktop]
depends_on: [s-998, s-1000]
---

# s-1001 — 妖精に「この箱はどうして落ちないの？」と聞ける

> 対応 Issue: [#1001](https://github.com/FRICK-ELDY/alchemy/issues/1001)

**届ける結果（体感 1 文）:** 選択した箱について妖精に相談し、確認できた構成と次に調べることを知り、連携を切った後も自分で編集を続けられる。

根拠: [ai-server 設計 §5–7](../../memo/ai-server-plan.md) · 前提: [送信前の確認](s-998-selection-consent.md)・[ローカル推論](s-1000-rust-local-inference.md)

## 保証する / しない

- **保証する**：本人だけの検証用ルームで、定型質問と許可済みの観察結果を実モデルに渡す。回答は読み取り専用。ローカルの事実表示とモデルが選んだ説明を区別する。
- **保証しない**：選択した箱だけから物理挙動の原因を必ず特定すること。重力、接触、掴み状態など未観察の条件の推測、任意の質問、編集・保存の代行。

## 説明の判断例

- **有効な剛体なし**：適用範囲を確認できた場合に限り「この箱を動かす有効な剛体が見当たらない」と説明する。Collider と剛体は別の役割だと案内する。
- **親に有効な剛体あり**：箱自身に `RigidBody` がなくても、親の剛体に含まれることを説明する。箱への追加を前提にしない。
- **自身に有効な剛体あり／範囲不明**：確認できた事実だけを示し、支持面や親の構成など、次に本人が確認できる項目を案内する。

## 完了条件

- [x] [Client の物理投影](../../../0_doc/architecture/client.md)と同じ判定を利用する。子の描画 Slot を選択した場合、無効な剛体、親子双方に有効な剛体がある場合、確認不能の場合を含めて試験する。（`ai_consent::observe::observe_rigid_body_scope` を `entity_enclosing_rigid_body` / `entity_object_root_collider_view` と統一；`ai_consent::tests::physics_projection_parity::physics_projection_parity_child_render_slot_invalid_rb_both_rb_and_unknown`）
- [x] 実モデルの候補 ID を手元の観察結果と照合する。不明な ID、矛盾した候補、自由文や操作命令を含む応答は採用しない。推論不可と、観察不足による判断保留を区別する。（`ai_consent::wire::decode_response`・`ai_consent::explain::verify_candidate_against_observation`・`AiServer.Backend.RustPort` 静的許可文言検証；`ai_consent::tests::explain_selected_box::{real_model_candidate_verification_separates_local_facts_and_rejects_contradictions,distinguishes_inference_unavailable_from_observation_deferred}`・`AiServer.RustPortTest`）
- [x] 回答表示、拒否、取消、期限切れのいずれでも `EditProposal` の送信、シーンの変更、Undo 履歴の追加、保存が発生しない。（`ai_consent/` は `&SceneStore` 読み取り専用で `EditProposal`/`Undo`/`Save` を参照しない；`ai_consent::tests::explain_selected_box::read_only_guarantee_selection_change_and_manual_editing_full_lifecycle`）
- [x] 回答待ちに選択先を変え、古い回答が新しい箱に表示されない。実モデルの停止時にも手動編集が続けられる。（`ai_consent::tests::explain_selected_box::read_only_guarantee_selection_change_and_manual_editing_full_lifecycle`・`ai_consent::tests::lifecycle_and_process::late_response_discarded_on_selection_a_b_a`）
- [x] Desktop で「AI なしで箱を作成 → 同意 → 実モデルに相談 → 連携オフ → 手動編集 → 明示保存 → AI なしで再入室」を再現し、試験条件と結果を記録する。（下節「実モデル E2E 試験条件と結果」・`ai_consent::tests::explain_selected_box::real_model_e2e_desktop_explain_selected_box_lifecycle`）
- [x] 実装と同じ PR で[Client 保証表](../../../0_doc/architecture/client.md)と[現行コード地図](../../../0_doc/architecture/current/README.md)を更新し、[信頼境界](../../../0_doc/architecture/trust-boundary.md)に読み取り専用の範囲を反映する。（`client.md`・`trust-boundary.md`・`current/02_runtime_flows.md`・`current/10_client_app.md` を更新）

## 実モデル E2E 試験条件と結果

- **実施日 / 環境**: 2026-12-23 / Windows Desktop クライアント（`client --features ai-experimental`, `rustc 1.99.1`）↔ WSL2 Linux x86_64 (`Ubuntu-26.04`, Docker `elixir:1.19-slim` 上の `ai-server --backend rust_port`) ↔ `ai-inference`（release ビルド、`setrlimit` + `PR_SET_NO_NEW_PRIVS` + Landlock + seccomp-bpf 適用）
- **使用モデル**: `bartowski/SmolLM2-135M-Instruct-GGUF`（`SmolLM2-135M-Instruct-Q4_K_M.gguf`、サイズ `105,454,432` B、SHA-256 `2e8040ceae7815abe0dcb3540b9995eaa1fa0d2ca9e797d0a635ae4433c68c2d`、`model_id = Smollm2 135M 8k Lc100K Mix1 Ep2`）
- **再現シナリオ**（`ai_consent::tests::explain_selected_box::real_model_e2e_desktop_explain_selected_box_lifecycle`）:
  1. **AI なしで箱を作成**: 同意 OFF・子プロセス起動ゼロのまま `+B` 同型の箱階層（`box[ObjectRoot]` → `view` → `render[MeshRenderer+BoxCollider]`, `assets` → `mesh[BoxMesh]` + `material[Material]`、`RigidBody` なし）を作成。
  2. **同意 → 実モデルに相談**: 三者許可・本人専用試験ルーム・自作箱由来・本人同意 ON のうえで子描画 Slot `render` を選択し確認送信。実モデル応答（`mock: false`, `candidate_id: missing_rigid_body`）を照合通過し、ローカル観察事実とモデル選択説明を分離表示（所要時間 **2,011 ms**、コンテナ起動＋SHA-256 検証＋モデル読込＋推論込み、`SceneStore::mutation_rev()` 変化ゼロ）。
  3. **連携オフ → 手動編集 → 明示保存 → AI なしで再入室**: 同意 OFF で子プロセス回収（`is_process_running() == false`）後、`box` へ手動で `RigidBody` を付与しスナップショット保存、`on_room_boundary()` による再入室後も AI OFF・子プロセス起動ゼロのまま `entity_enclosing_rigid_body == Some(box_root)` を維持することを確認（`1 passed; 0 failed`）。
- **Elixir Port 実推論確認**: `ai-server` の `mix test test/ai_server/rust_port_test.exs --include real_inference`（`4 tests, 0 failures`, 5.2s）で 3 候補区別・入力/出力トークン上限超過・自由文/操作命令拒否（`:invalid_backend_response`）を確認。
