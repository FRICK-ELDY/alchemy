---
id: x014b
slug: world-voice-p2p-gate
status: done
---

# x014b — world 音声経路門番（未成年 P2P 強制無効・`allow_p2p: false`）

> **ID:** `x014b` · **slug:** `world-voice-p2p-gate` · **status:** `done` · **area:** `[world, client, docs]` · **depends_on:** `[x0146]`

体感 1 文: 入室トークン応答に `allow_p2p: false` が刻印され、未成年関与・非相互フレンドの P2P 経路が構造的に封じられる。

根拠: [Protection_of_Minors_in_Calling_Services.md](../Protection_of_Minors_in_Calling_Services.md) Phase 3.2 · §5.2 候補1 · §5.4 · [x0146](x0146-world-content-rating-gate.md)

---

## 保証する / しない（本スライス）

| 保証する | 保証しない |
|:---|:---|
| `World.VoiceRouting.allow_p2p/1` を唯一の判定点として置き、本波では**入力に関わらず定数 `false`** を返す（P2P トランスポートが存在しない以上、判定ロジックを先行実装しない） | 成人・相互フレンド間のダイレクト P2P トランスポート実接続・ICE/QUIC 交渉、および `minor`・非相互フレンド・S2S 照会失敗を見る本判定述語（P2P 実装波で同関数内に追加） |
| 本波では全入室セッションを `relay-server`（`zenohd`）経由に固定するため、`POST /api/v1/rooms/:room_id/tokens` 応答に `allow_p2p: false` を常時刻印する。`/tokens` 経路に `AuthAccess` フレンド照会（S2S）を**追加しない**（障害点と遅延を増やさない） | 改造クライアント同士が Alchemy 外チャネルで独自に IP を交換することの防止 |
| `client` が Room Token 応答の `allow_p2p`（欠落時は fail-closed で `false`）を保持する。本波の音声 WAN は設定済み Relay への mTLS クライアント接続のみとし、真値の応答、Relay 切断・再接続失敗でも peer 接続・探索・平文へフォールバックしない | 申告ベース `age_tier` の実年齢証明（§5.4）、接続先の Relay / world からの IP 秘匿 |

---

## Phase

| Phase | 内容 | 状態 |
|:---|:---|:---|
| 0 | Slice + 目次 | **done** |
| 1 | `World.VoiceRouting` 定数 `false` + `/tokens` `allow_p2p` 刻印 + `client` 受領保持 + テスト | **done** |

## 完了条件

1. `World.VoiceRouting.allow_p2p/1` が `minor` / `adult` いずれの入力でも `false` を返し、既存の visibility 認可とは別に、音声経路判定のための S2S 呼び出しを追加していないことをテストで示す。
2. `POST /api/v1/rooms/:room_id/tokens` の JSON 応答に `allow_p2p: false` が含まれる。
3. `client` が `allow_p2p` をデシリアライズ（未指定時 `false`）してセッション状態に保持する。
4. [trust-boundary.md](../../0_doc/architecture/trust-boundary.md) と [world-server.md](../../0_doc/architecture/world-server.md) に `allow_p2p` 門番と申告ベース前提を追記する。
5. [x0154](x0154-client-voice-report-ui-and-wan-e2e.md) で接続先を観測し、正常時と Relay 障害時に直接のクライアント間音声経路が開かないことを確認する（**x0154 の完了条件**。本スライスの `done` は条件 1〜4 で判定する）。

## 後続

- [x0151](x0151-client-zenoh-voice-bus-and-fast-mute.md) Zenoh Relay 音声送受信配線
- [x0152](x0152-client-personal-space-and-voice-ui.md) 未成年 P2P ロック UI 表示

← [目次](../README.md) · [x0146](x0146-world-content-rating-gate.md) · [親文書](../Protection_of_Minors_in_Calling_Services.md)
