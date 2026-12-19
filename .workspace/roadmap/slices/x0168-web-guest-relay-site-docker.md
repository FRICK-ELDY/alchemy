---
id: x0168
slug: web-guest-relay-site-docker
status: done
---

# x0168 — relay-agent / wt-gateway Docker 常設（拠点 Compose）

> **ID:** `x0168` · **slug:** `web-guest-relay-site-docker` · **status:** `done` · **area:** `[relay, docs, ci]` · **surface:** `[web]` · **depends_on:** `[x0167]`  
> **Issue:** [#687](https://github.com/FRICK-ELDY/alchemy/issues/687)

体感 1 文: 拠点（zenohd + agent + gateway）を Compose 一式で起こし、ホスト cargo 常設をやめる。

根拠: [web-guest-slice-plan.md](../memo/web-guest-slice-plan.md) · x0166/x0167 非保証「agent/gateway Docker イメージ」

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `relay-agent` / `alchemy-wt-gateway` Dockerfile（Apache-2.0） | CDN / 非 loopback Gateway |
| Compose で zenohd + agent + gateway 同居 | auth/world 同梱 |
| CI がイメージ結線で allocate→frame | Chrome CI・マルチリレー |

## 完了条件

1. [x] Dockerfile + Compose オーバーレイ。
2. [x] CI スモークがイメージ経路。
3. [x] architecture の host-cargo 常設非保証を更新。

## 実装メモ

- CI Linux: gateway/agent（と fixture JWKS）は **host network**（WAN 証 SAN=`127.0.0.1` のまま `tls/127.0.0.1:7547`）。
- agent は `network_mode: service:wt-gateway` で P0-4 loopback cleartext を維持。
- フィクスチャ JWKS は profile `fixture-jwks`（`http://127.0.0.1:8099/...`）。auth+world は `http://127.0.0.1:4103/...`。
- ホスト `cargo` はスモーク client bin のみ。

← [分割計画](../memo/web-guest-slice-plan.md) · [x0167](x0167-web-guest-auth-world-phoenix-edge.md)
