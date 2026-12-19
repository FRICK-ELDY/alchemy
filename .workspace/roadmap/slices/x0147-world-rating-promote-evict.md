---
id: x0147
slug: world-rating-promote-evict
status: done
---

# x0147 — レーティング昇格時の minor 退室

> **ID:** `x0147` · **slug:** `world-rating-promote-evict` · **status:** `done` · **area:** `[world, docs]` · **depends_on:** `[x0146]`

体感 1 文: 部屋が途中で 18+ に上がると、未成年は再入室できずホームへ戻される。

根拠: [Protection_of_Minors_in_Calling_Services.md](../Protection_of_Minors_in_Calling_Services.md) · [x0146](x0146-world-content-rating-gate.md)

---

## 保証する / しない（本スライス）

| 保証する | 保証しない |
|:---|:---|
| `all_ages` → `adult_social` / `nsfw` 昇格時に `room_key` epoch を回転し、**新規発行 Token の鍵を新 epoch に切り替える**（旧 Token は probe で epoch 進行を検知できる） | 発行済み JWT / Room Token の個別即時 revoke 一覧 API；**host 側 prev grace（≈ Token TTL）中の旧鍵受信の遮断**（host 側作業・x0148 以降） |
| 再発行は [x0146](x0146-world-content-rating-gate.md) AccessGate で minor を拒否する | minor を `denied_subs` に恒久追加すること（kick deny とは別経路） |
| ホスト／権限者向けの昇格 API または既存更新経路 | 連合へのレーティング伝播 |
| クライアント／ホストが鍵失効を検知して再 Token または退室できること（既存 key epoch 経路に乗せる） | 音声通報・監査ログ |

---

## Phase

| Phase | 内容 | 状態 |
|:---|:---|:---|
| 0 | Slice + 目次 | **done** |
| 1 | 昇格 + key rotate + 否定系テスト | **done** |

## 完了条件

1. 昇格操作が `content_rating` を更新し、`room_key_epoch` が上がる。
2. 昇格後の Token 再発行は新 epoch・新鍵になり、`GET …/room_key_epoch` で旧 Token 保有者も epoch 進行を検知できる（既存 epoch 経路に整合）。旧鍵は `RoomKeyGrace` / host の prev grace（≈ TTL）の間 host 側で開けうる（world 保証外・上表）。
3. minor の再 Token 要求は 403。adult は再 Token 可能。
4. minor を `denied_subs` に入れない。

## 実装メモ

- API: `PUT /api/v1/rooms/:room_id/content_rating`（body `content_rating`）。owner のみ（403 `owner_only`）。ドメインは `World.Rooms.promote_content_rating/3`（`RoomKey`・`visibility` narrow と同じ epoch CAS + `RoomKeyGrace`）。
- 評価順: sub 解決 → `content_rating` parse（422）→ 目標レーティングの tier ゲート（403 `content_rating_forbidden`）→ 部屋取得（404）→ owner（403 `owner_only`）。
- **昇格のみ**（`all_ages` < `adult_social` < `nsfw`）。同一値は no-op（epoch 据え置き・200）、降格は 422 `rating_demote_forbidden`、不正値は 422 `invalid_content_rating`。CAS 競合中に別の昇格が同等以上へ到達したら成功扱い（応答は保存済みレーティング）。`adult_social` → `nsfw` も回転する（単純化）。
- 呼び出し元の `age_tier` が**目標**レーティングを持てない（minor）なら 403 `content_rating_forbidden`（x0146 と同一述語）。
- `denied_subs` / active host lease / handover candidate には触れない。minor が active host の場合は再 Token が 403 になるため失効に任せる（即時クリアは非保証）。
- レート制限は `:room_visibility` バケットを共有。

## 触ったファイル

- `world-server/lib/world/content_rating.ex`（`rank/1` · `promotion?/2`）· `rooms.ex` · `rooms/room_key.ex` · `rooms/room.ex`（コメント）
- `world-server/lib/world_web/router.ex` · `controllers/room_controller.ex` · `controllers/fallback_controller.ex` · `plugs/rate_limit.ex`
- テスト: `test/world_web/controllers/room_content_rating_test.exs`（x0147 describe）· `test/world/content_rating_test.exs`
- 文書: [world-server.md](../../0_doc/architecture/world-server.md) · [trust-boundary.md](../../0_doc/architecture/trust-boundary.md)

## 後続

- [x014b](x014b-world-voice-p2p-gate.md) world 音声経路門番（`allow_p2p: false`）
- [x014c](x014c-world-connection-audit-log.md) 接続メタデータ監査ログ（90日自動パージ）
- [x0153](x0153-world-voice-report-api.md) 当事者録音クリップ通報受付 API

← [目次](../README.md) · [x0146](x0146-world-content-rating-gate.md) · [親文書](../Protection_of_Minors_in_Calling_Services.md)
