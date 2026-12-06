# x0147 — レーティング昇格時の minor 退室

> **ID:** `x0147` · **slug:** `world-rating-promote-evict` · **status:** `planned` · **area:** `[world, docs]` · **depends_on:** `[x0146]`

体感 1 文: 部屋が途中で 18+ に上がると、未成年は再入室できずホームへ戻される。

根拠: [Protection_of_Minors_in_Calling_Services.md](../Protection_of_Minors_in_Calling_Services.md) · [x0146](x0146-world-content-rating-gate.md)

---

## 保証する / しない（本スライス）

| 保証する | 保証しない |
|:---|:---|
| `all_ages` → `adult_social` / `nsfw` 昇格時に `room_key` epoch を回転し、既存 Room Token を無効化する | 発行済み JWT / Room Token の個別即時 revoke 一覧 API |
| 再発行は [x0146](x0146-world-content-rating-gate.md) AccessGate で minor を拒否する | minor を `denied_subs` に恒久追加すること（kick deny とは別経路） |
| ホスト／権限者向けの昇格 API または既存更新経路 | 連合へのレーティング伝播 |
| クライアント／ホストが鍵失効を検知して再 Token または退室できること（既存 key epoch 経路に乗せる） | 音声通報・監査ログ |

---

## Phase

| Phase | 内容 | 状態 |
|:---|:---|:---|
| 0 | Slice + 目次 | **done** |
| 1 | 昇格 + key rotate + 否定系テスト | planned |

## 完了条件

1. 昇格操作が `content_rating` を更新し、`room_key_epoch` が上がる。
2. 昇格前に発行された Room Token は受理されない（既存 epoch / 鍵検証に整合）。
3. minor の再 Token 要求は 403。adult は再 Token 可能。
4. minor を `denied_subs` に入れない。

## 後続

- 音声・P2P・監査・通報は親文書の後続未発行帯

← [目次](../README.md) · [x0146](x0146-world-content-rating-gate.md) · [親文書](../Protection_of_Minors_in_Calling_Services.md)
