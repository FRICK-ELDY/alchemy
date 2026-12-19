---
id: x0167
slug: web-guest-auth-world-phoenix-edge
status: done
---

# x0167 — auth+world mint CI + world Phoenix 公開入口配信

> **ID:** `x0167` · **slug:** `web-guest-auth-world-phoenix-edge` · **status:** `done` · **area:** `[world, auth, relay, docs, ci]` · **surface:** `[web]` · **depends_on:** `[x0165, x0166]`  
> **Issue:** [#686](https://github.com/FRICK-ELDY/alchemy/issues/686)

体感 1 文: 公開シェルは world が配り、CI は本物の auth/world ticket で本番 gateway 入室まで通る。

根拠: [web-guest-slice-plan.md](../memo/web-guest-slice-plan.md) · x0166 非保証「auth+world Compose」· D15 配信主体

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| world Plug が `web-guest/static/public` を x015e 相当ヘッダで配信 | shell.js → LiveView / wasm 化 |
| auth CORS（公式 Origin、fail-closed） | 任意 Origin・login プロキシ |
| CI: auth+world mint → allocate → `KIND_FRAME_DELTA` | agent/gateway Docker（x0168） |
| x0166 フィクスチャ JWKS 経路は残置 | Chrome CI |

## 完了条件

1. [x] world `WEB_GUEST_STATIC_DIR` Plug + ヘッダパリティ検証。
2. [x] auth `AUTH_CORS_ORIGINS`（未設定は CORS オフ）。
3. [x] `.scripts/smoke-compose-wt-auth-world.sh` + CI 緑。
4. [x] architecture / README / slice-plan 更新。

## 実装メモ

- S0 秘密・WT クライアントはブラウザ JS のまま（Elixir に上げない）。
- Caddy は必須経路にしない（非推奨注記）。

← [分割計画](../memo/web-guest-slice-plan.md) · [x0166](x0166-web-guest-compose-agent-prod-gateway.md)
