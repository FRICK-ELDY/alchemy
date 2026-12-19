---
id: x0144
slug: zoning-wire-enums
status: done
---

# x0144 — ゾーニングワイヤ列挙（AgeTier / ContentRating）

> **ID:** `x0144` · **slug:** `zoning-wire-enums` · **status:** `done` · **area:** `[protocol, docs]` · **depends_on:** `[]`

体感 1 文: 年齢区分と部屋レーティングの名前がワイヤ契約に固定される。

根拠: [Protection_of_Minors_in_Calling_Services.md](../Protection_of_Minors_in_Calling_Services.md) ゾーニング先行 · Phase 1（音声スキーマは本スライス外）

---

## 保証する / しない（本スライス）

| 保証する | 保証しない |
|:---|:---|
| `protocol` に `AgeTier` / `ContentRating` 列挙を追加し、既存フィールド番号を壊さない | auth / world / client の実行ゲート |
| 名前と数値の対応が auth JWT・Room `content_rating`・将来のワイヤで参照できる契約になる | `AudioFrame`・通報スキーマ・音声トピック |
| | 連合・P2P・監査ログ |

---

## Phase

| Phase | 内容 | 状態 |
|:---|:---|:---|
| 0 | Slice + 目次 | **done** |
| 1 | `.proto` 列挙追加 + 生成物 | **done** |

## ワイヤ

- Proto: `AgeTier` / `ContentRating`（`alchemy.zoning` · `protocol/proto/zoning.proto`）
- `PROTOCOL_PIN` 据え置き（既存 peer メッセージ未搭載の加算列挙）

## 完了条件

1. `AgeTier`（`UNSPECIFIED` / `MINOR` / `ADULT`）と `ContentRating`（`UNSPECIFIED` / `ALL_AGES` / `ADULT_SOCIAL` / `NSFW`）が `protocol` に存在する。
2. 既存フィールド番号・既存メッセージのワイヤ互換を壊していない。
3. 音声・通報関連メッセージは本スライスに含まれていない。

## 触ったファイル

- `protocol/proto/zoning.proto` · `protocol/build.rs` · `protocol/src/lib.rs`
- [README.md](../README.md) · [Protection_of_Minors_in_Calling_Services.md](../Protection_of_Minors_in_Calling_Services.md)

## 後続

- [x0145](x0145-auth-age-tier-jwt.md) auth Age Gate + JWT `age_tier`
- [x0146](x0146-world-content-rating-gate.md) world カタログ／入室ゲート
- [x0149](x0149-audio-wire-contract.md) 音声ワイヤ契約と Ed25519 送信者署名

← [目次](../README.md) · [親文書](../Protection_of_Minors_in_Calling_Services.md)
