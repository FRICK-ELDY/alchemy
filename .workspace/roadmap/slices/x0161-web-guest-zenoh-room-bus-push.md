---
id: x0161
slug: web-guest-zenoh-room-bus-push
status: done
---

# x0161 — ZenohRoomBus 本番 push subscribe + Compose CI

> **ID:** `x0161` · **slug:** `web-guest-zenoh-room-bus-push` · **status:** `done` · **area:** `[relay, docs, ci]` · **surface:** `[web]` · **depends_on:** `[x015f, x0158, x015a]`  
> **Issue:** [#674](https://github.com/FRICK-ELDY/alchemy/issues/674)

体感 1 文: Gateway が実 zenohd 部屋の `…/frame` を購読し、Host put がブラウザ狭い本線の frame_delta になる。

根拠: [x015f](x015f-web-guest-live-wt.md)（live WT は InMemory でバス本線を満たしてよい）・[x0158](x0158-wt-gateway-zenoh-echo.md)（mTLS open / put / query は済・push stub）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `ZenohRoomBus::subscribe` が `declare_subscriber` し、リモート sample が有界 inbox → `poll_inbound` になる | フル Moore Interest / 音声 / 編集本線 |
| live 認証後工場が allocate identity で `ZenohRoomBus::open_mtls` を使える（ハーネスは InMemory 注入可） | ブラウザ本番 JWKS mint / renew タイマー |
| リース更新で RoomBus 差し替え後に frame を再 subscribe | CDN エッジ配備 |
| Compose CI（WAN zenohd ACL）で Host frame put → Guest `KIND_FRAME_DELTA` が緑 | デモ bin 既定の zenohd 必須化（x0160 は InMemory のまま） |

## 完了条件

1. [x] `ZenohRoomBus` push 実装（自 put の inbox 偽装なし・満杯 drop）
2. [x] `drive_connection` が allocate / リース差し替えで Zenoh 工場＋再 subscribe 可能
3. [x] `.scripts/smoke-compose-wt-zenoh-push.sh` + CI job が緑
4. [x] architecture / README / slice-plan の非保証文言を更新

← [x015f](x015f-web-guest-live-wt.md) · [web-guest-slice-plan](../memo/web-guest-slice-plan.md)
