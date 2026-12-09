---
id: s-565
slug: grab-release-commit-acked-seq
status: done
area: [client]
surface: [desktop, vr]
depends_on: [s-558, x00af, x00f4]
---

# s-565 — Grab 離し姿勢の Scene Store Commit と `acked_intent_seq` 配線

> 対応 Issue: [#565](https://github.com/FRICK-ELDY/alchemy/issues/565)

**届ける結果（体感 1 文）:** オブジェクトを掴んで離した直後にすぐ掴み直しても旧フレームで勝手に外れず、通常の Grab 解放時には移動した座標が 1 回の `EditProposal` として Scene Store へ確定される。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `OwnedPrediction` が現在の Grab 開始後に送信された最初の `InputEvent.intent_seq`（`held_grab_min_seq`）を記録し、`RenderFrame.acked_intent_seq[local_slot] < held_grab_min_seq` の旧フレームでは `held_host_confirmed` の確定および `ENTITY_HOLDER_NONE` による早期 Snap を抑止する（他スロット保持・無効 `local_holder` は即 Snap） | クライアント強制切断・クラッシュ時のホスト側自動 Commit（案 A: クライアント発 `EditProposal` 契約） |
| Room フレームの `acked_intent_seq[local_slot]` をキャッシュし、Cell/LOD フレーム（`acked_intent_seq` 空）受信時も直近の Room ack で旧フレーム判定を維持する（Room ack 未受信時は従来の `Entity.holder` / 距離ヒューリスティック判定へフォールバック） | 投げ・重力落下後の静止位置での遅延 Commit、および離した直後の物理移動・RTT 遅延によるホスト側 `STALE_PRECONDITION` リジェクト時の自動リトライ（既存の `x00f4` 楽観 `expected_hash` 契約どおり best-effort） |
| Desktop / XR の通常 Grab 解放時に、開始位置から `1e-4m` 超変化した有限な `POS_{X,Y,Z}` のみを既存の多軸 `EditProposal`（`x00f4` 契約）で 1 回だけ Scene Store へ Commit する | 回転フィールドの Scene Store Commit（既存 `edit_field_id::POS_{X,Y,Z}` 多軸バッチ契約に合わせる）・XR 把持手トラッキング喪失時の自動 Commit |
| ホスト reject による強制解放、所有権切替、および未移動の解放では `EditProposal` を送信しない | プロトコル変更（`PROTOCOL_PIN` 据え置き）・新規依存クレート追加 |

## 完了条件

- [x] `OwnedPrediction` が `held_grab_min_seq` と `RenderFrame.acked_intent_seq[local_slot]` を照合し、再グラブ直後の旧フレームによる誤確認・早期 Snap を抑止する単体テストがある
- [x] Desktop / XR の通常 Grab 解放時に dirty な `POS_{X,Y,Z}` のみを 1 `EditProposal` で送信する（host reject 時・未移動時は送信しない）
- [x] 関連単体テスト・`cargo clippy -- -D warnings`・`cargo fmt --check` がすべて通る
- [x] [client.md](../../../0_doc/architecture/client.md) と [feel_edit_experience.md](../../feel_edit_experience.md) を更新した
