---
id: x0166
slug: web-guest-compose-agent-prod-gateway
status: done
---

# x0166 — Compose 上の agent + 本番 gateway 結線スモーク

> **ID:** `x0166` · **slug:** `web-guest-compose-agent-prod-gateway` · **status:** `done` · **area:** `[relay, docs, ci]` · **surface:** `[web]` · **depends_on:** `[x0161, x0163]`  
> **Issue:** [#684](https://github.com/FRICK-ELDY/alchemy/issues/684)

体感 1 文: WAN zenohd（Compose）と実 relay-agent / 本番 `alchemy-wt-gateway` をホスト cargo で結線し、実 HTTP allocate 経由でライブ WT 入室が通る。

根拠: [web-guest-slice-plan.md](../memo/web-guest-slice-plan.md) · x0163 非保証「Compose への relay-agent / gateway 常設」· x0161 Compose zenohd のみ

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| スモークが zenohd(Compose) + JWKS フィクスチャ + **実 relay-agent allocate** + **本番 bin** を起動してライブ WT 入室する | agent/gateway の Docker イメージ常設 |
| RS256 正当 ticket → allocate 成功 → Host put → `KIND_FRAME_DELTA` | auth+world Compose 常設・shell S0 実 HTTP |
| 偽署名 ticket は入室拒否（allocate なし） | Chrome CI / Playwright |
| CI workflow + architecture 非保証更新 | CDN・非 loopback 公開 |

## 完了条件

1. [x] `.scripts/smoke-compose-wt-prod-gateway.sh` が zenohd + JWKS + agent + prod gateway + smoke を結線する。
2. [x] スモーク bin が実 `HttpWtAllocate` 経路で frame_delta を観測し、偽署名を拒否する。
3. [x] CI workflow が緑。
4. [x] architecture / README / slice-plan を更新。

## 実装メモ

- Compose は zenohd のみ（x0161 同型）。agent / gateway はホスト `cargo run`。
- JWKS は `wt-gateway/testdata/jwks/`（auth/world 不要）。

← [分割計画](../memo/web-guest-slice-plan.md) · [x0161](x0161-web-guest-zenoh-room-bus-push.md) · [x0163](x0163-web-guest-jwks-live-lease-timer.md)
