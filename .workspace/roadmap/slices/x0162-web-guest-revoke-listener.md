---
id: x0162
slug: web-guest-revoke-listener
status: done
---

# x0162 — Web Guest: world→Gateway revoke HTTP listener プロセス結線

> **ID:** `x0162` · **slug:** `web-guest-revoke-listener` · **status:** `done` · **area:** `[relay, docs, ci]` · **surface:** `[web]` · **depends_on:** `[x015c, x015f]`  
> **Issue:** [#676](https://github.com/FRICK-ELDY/alchemy/issues/676)

体感 1 文: 追い出された Web Guest のライブ WT が、world の kick/deny 後に Gateway の internal HTTP 経由で即切れる。

根拠: [x015c](x015c-web-gateway-kick-revoke.md)（リクエスト形は固定・プロセス結線は後続）· [x015f](x015f-web-guest-live-wt.md)（ライブ待受）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| loopback internal HTTP が world 契約どおり `POST /internal/v1/wt/revoke` を受け、対象 `(sub, room_id)` のライブ WT を `session_revoked` で閉じ RoomBus/mTLS を破棄する | CDN／非 loopback 公開、到達 SLA、durable retry |
| `x-alchemy-internal-token` 無し・不一致は切断しない（401） | ブラウザ JWKS E2E、リース自動更新、prod 統合 compose |
| 非対象セッションは巻き込まれない | ネイティブ mTLS 瞬時 revoke |

## 完了条件

1. [x] `live-wt` で Conn cancel レジストリ + `drive_connection` が外部 revoke で `SessionRevoked` 切断する。
2. [x] loopback `POST /internal/v1/wt/revoke` + token → `apply_revoke` → cancel（マッチ 0 も 200）。
3. [x] 偽 token → 401・切断なし；非対象生存の自動テストが緑。
4. [x] architecture / README / slice-plan の「listener 未結線」非保証を本スライス範囲へ更新。

## 実装メモ

- env: `WT_GATEWAY_INTERNAL_LISTEN`（既定 `127.0.0.1:7451`）、`WT_GATEWAY_INTERNAL_TOKEN`（有効化時必須・fail-closed）
- 新規 HTTP フレームワークなし（`tokio::net` 生 HTTP；relay-agent 同型）
- デモ bin は任意結線；完了条件の正は自動テスト

← [x015c](x015c-web-gateway-kick-revoke.md) · [web-guest-slice-plan](../memo/web-guest-slice-plan.md)
