---
id: x0165
slug: web-guest-shell-s0-wiring
status: done
---

# x0165 — Web Guest shell S0 結線（login → tokens → session_sk → lease）

> **ID:** `x0165` · **slug:** `web-guest-shell-s0-wiring` · **status:** `done` · **area:** `[client, docs, ci]` · **surface:** `[web]` · **depends_on:** `[x015a, x015d, x0163, x0164]`  
> **Issue:** [#682](https://github.com/FRICK-ELDY/alchemy/issues/682)

体感 1 文: 静的シェルが S0 login → `/tokens` → RAM の `session_sk` → WT 入室 → リース更新まで結線する。

根拠: [web-guest-slice-plan.md](../memo/web-guest-slice-plan.md) · x0163 非保証「静的 shell.js の login / `/tokens` / `session_sk`」· `lease.rs` Non-guarantees

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `shell.js` が `remember_me:false` の login と Bearer `/tokens`（`session_pub` base64url）を呼ぶ | Chrome / Playwright CI |
| `session_sk` は RAM のみ（`localStorage` / `sessionStorage` / ディスクなし；refresh 非保存） | wasm パッケージ化 / wasm-bindgen |
| `LeaseRenewScheduler` 相当で `KIND_LEASE_RENEW` を制御 Stream に送り ACK / deny を処理する | Remember Me (S1) |
| 既存 `?live=1` オペレータ ticket 経路は維持 | Compose への auth+world+agent 常設；デモ bin の lease ACK（`spk_hash` 無し） |
| stub / CI grep で契約キー（`remember_me:false`・lease kind・POP 接頭辞）を固定 | 封印 `RenderFrame` / WebGPU / フル Moore |

## 完了条件

1. [x] `?s0=1`（demo ゲート）で login→tokens→session_sk→join→lease のコードパスがある。
2. [x] `?s0=1&stub=1` でネットワーク無しに session 材料＋lease フレーム生成まで到達できる。
3. [x] README に手順がある。
4. [x] public-edge check / web-guest テストが緑。architecture の当該非保証を更新。

## 実装メモ

- Ed25519 はブラウザ `SubtleCrypto`（新規依存なし）
- パスワードはフォームのみ（URL クエリに載せない）
- デモ Gateway（x0160）は `spk_hash: None` のため lease は deny になり得る；ACK 成功は本番 JWKS ticket 経路

← [分割計画](../memo/web-guest-slice-plan.md) · [x015a](x015a-web-guest-minimal-join.md) · [x0163](x0163-web-guest-jwks-live-lease-timer.md) · [x0164](x0164-web-guest-narrow-canvas-preview.md)
