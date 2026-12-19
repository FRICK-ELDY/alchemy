---
id: x0163
slug: web-guest-jwks-live-lease-timer
status: done
---

# x0163 — Web Guest 本番 JWKS ライブ経路 + リースタイマー結線

> **ID:** `x0163` · **slug:** `web-guest-jwks-live-lease-timer` · **status:** `done` · **area:** `[relay, client, docs, ci]` · **surface:** `[web]` · **depends_on:** `[x015d, x015f, x0161]`  
> **Issue:** [#678](https://github.com/FRICK-ELDY/alchemy/issues/678)

体感 1 文: world JWKS 署名の ticket でライブ WT に入れ、`RENEW_HINT` でリース更新が回る。

根拠: [web-guest-slice-plan.md](../memo/web-guest-slice-plan.md) · [08_relay.md](../../0_doc/architecture/current/08_relay.md) 非保証「ブラウザ本番 JWKS E2E / リースタイマー結線」

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `live-wt` 本番 bin が `WORLD_JWKS_URL` + `RELAY_WT_ALLOCATE_URL` で `JwtTicketVerifier` / `HttpWtAllocate` / `zenoh_bus_factory` を結線して待受する | Chrome / Playwright CI；静的 `shell.js` の login / `/tokens` / `session_sk` |
| 自動テスト: 実 JWKS HTTP + RS256 署名 ticket → ライブ WT 入室成功；偽署名拒否 | Compose への relay-agent / gateway 常設 |
| 自動テスト: ライブ WT 上で時計加速後の `KIND_LEASE_RENEW` → ACK（`RecordingAllocate` `lease_renew`） | 描画・フル Moore・音声・S1 |
| `web-guest` に `RENEW_HINT_SECS` ベースのリースタイマー API（`now` 注入）と単体テスト | デモ bin の Fixed JWT 廃止（x0160 は維持） |

## 完了条件

1. [x] `cargo run --features live-wt --bin alchemy-wt-gateway` が必須 env で起動する（欠落は fail-closed exit）。
2. [x] `cargo test --features vector-harness,live-wt --test live_wt_jwks_lease` が緑（JWKS 入室・偽署名・リース ACK）。
3. [x] `web-guest` リースタイマー API のテストが緑。
4. [x] architecture / README / slice-plan の当該非保証を本スライス範囲へ更新。

## 実装メモ

- CI 正本は Rust `wtransport` クライアント（既存 `live_wt_*` と同型）
- テスト JWKS フィクスチャ: `wt-gateway/testdata/jwks/`
- タイマーは呼び出し側が `now` / 送信を注入（ブラウザ `setInterval` 非依存）

← [分割計画](../memo/web-guest-slice-plan.md) · [x015d](x015d-web-guest-lease-renewal.md) · [x015f](x015f-web-guest-live-wt.md) · [x0161](x0161-web-guest-zenoh-room-bus-push.md)
