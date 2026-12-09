---
id: s-558
slug: desktop-grab-holder-authority
status: done
area: [client]
surface: [desktop]
depends_on: [x00ab, x00af]
---

# s-558 — Desktop グラブ振り回し耐性（`Entity.holder` 権威判定への移行）

> 対応 Issue: [#558](https://github.com/FRICK-ELDY/alchemy/issues/558)

**届ける結果（体感 1 文）:** Desktop でオブジェクトをグラブした後にマウスを素早く振り回しても、予測と権威の遅延差でグラブが誤解除されず、ボタンを離すかホスト側で解放・他者奪取されるまで安定して持ち続けられる。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `WorldView::entity_holders` を Frame/Snapshot 適用済みエンティティ（upsert / remove / replace / AOI prune / LOD）と同期維持する（Manifest 初期シードのみの未受信エンティティは未登録） | プロトコル変更・`acked_intent_seq` のクライアント側配線 |
| `local_user_root` から自スロットのワイヤ `Entity.holder` を導出し、`wire_holder == local_holder` の間は距離遅延にかかわらず `OwnedPrediction` が `Keep` を維持する（誤 Reject しない）。無効な `local_holder`（`0` や範囲外）は fail-open しない | Grab 解放直後に飛行中の旧 Frame が届く前に同一エンティティを即座に再グラブした場合のレース（旧 `holder == mine` 確認→旧解放 `NONE` による早期 Snap；`acked_intent_seq` 配線で後続解消） |
| `wire_holder` が他スロット所有ならグレースを待たず即 Snap（Reject）、一度ホスト確認後に `ENTITY_HOLDER_NONE` へ戻った場合も即 Snap、未確認 `ENTITY_HOLDER_NONE` はグレース超過（既定 6 net tick≒200ms）で Snap する | Desktop の Grab 回転追従・距離クランプ半径の変更（`MAX_GRAB_HIT_DISTANCE = 5.0m` のまま） |
| 同一 `net_tick` の複数セル適用（`same_tick_cell_merge`）でもグレース消費を 1 tick あたり最大 1 回に抑え、Presence 未確定・未受信シード等で holder メタデータが取れない場合のみ従来の距離ヒューリスティックへフォールバックする | XR 側の `OwnedPrediction` 統合（XR は `XrFrameCore` の終点ロック経路のまま） |

## 完了条件

- [x] `WorldView` が `entity_holders` を全 Frame/Snapshot 更新・削除・prune・LOD 経路で同期維持する
- [x] `OwnedPrediction::reconcile_held_with_holder` が `Entity.holder` 権威判定・同一 tick 重複抑止・無効 holder 防御・フォールバックを実装し、単体テストがある
- [x] `apply_frame` が `Applied` 経路でのみロックネスト・TOCTOU なしで `entity_holders` と `frame.tick` を `SharedState::reconcile_held_on_authority` へ渡す
- [x] 関連単体テスト・`cargo clippy -- -D warnings`・`cargo fmt` がすべて通る
- [x] [client.md](../../../0_doc/architecture/client.md) の `Entity.holder` 保証行を更新した
