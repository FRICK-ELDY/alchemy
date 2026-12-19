---
id: x015f
slug: web-guest-live-wt
status: done
---

# x015f — Web Guest ライブ WebTransport 入室（薄い B）

> **ID:** `x015f` · **slug:** `web-guest-live-wt` · **status:** `done` · **area:** `[relay, client, docs, ci]` · **surface:** `[web]` · **depends_on:** `[x015a, x015e]`  
> **Issue:** [#670](https://github.com/FRICK-ELDY/alchemy/issues/670)

体感 1 文: ブラウザ（または同等の WebTransport クライアント）がライブ QUIC で Gateway に入り、狭い Intent / frame / snapshot 本線が実ソケットで通る。

根拠: [x015a](x015a-web-guest-minimal-join.md) 後続「薄い B」 · [web-guest-slice-plan.md](../memo/web-guest-slice-plan.md) · [web-guest-transport-auth-design.md](../memo/web-guest-transport-auth-design.md)

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `wt-gateway` が feature `live-wt` で **`wtransport` ライブ待受**し、既存 [`AuthGateway`](../../../wt-gateway/src/auth.rs) / [`NarrowJoinBridge`](../../../wt-gateway/src/join.rs) 契約に結線する | フル Moore / 音声 / 編集本線 |
| 実ソケット往復で **Intent 1 + frame/cell 1 + snapshot 1** が再現手順（自動テスト）で通る | CDN エッジ配置・本番 JWKS 必須（テストは Fixed JWT double 可） |
| ブラウザ静的シェルが **WebTransport + `alchemy-wt/1`** で ticket → 狭い本線を試せる導線（ループバック／自己署名ハッシュ） | `ZenohRoomBus` 本番 push subscribe 完了（本スライスは `InMemoryRoomBus` でバス本線を満たしてよい） |
| 新規依存 `wtransport`（人承認 2026-12-13）と実行に必要な `tokio` を `Cargo.toml` に `Human-approved` 注記 | Remember Me（S1）、描画（WebGPU）、ブラウザ Host |

## 完了条件

1. [x] `cargo test --features vector-harness,live-wt` でライブ WT サーバ↔クライアントの狭い join 往復が緑。
2. [x] `client/web-guest/static` にライブ入室の手動手順（cert hash・`protocols`・診断）が書かれている。
3. [x] architecture（`08_relay` / `client` / trust-boundary の該当非保証）が「ライブ待受は非保証」から本スライス範囲へ更新されている。
4. [x] CI の `wt-gateway-check` が `live-wt` を含む。

## 実装メモ

- `wt-gateway`: feature `live-wt` → `wtransport` + `tokio`；モジュール `live`；integration `tests/live_wt_narrow_join.rs`
- `client/web-guest`: `live_join` ヘルパ（auth ticket フレーム／inbound decode）+ `shell.js` ライブ導線
- 依存承認: `wtransport` 2026-12-13；runtime の `tokio` は同梱として `Human-approved` 注記

← [分割計画](../memo/web-guest-slice-plan.md) · [x015a](x015a-web-guest-minimal-join.md) · [x015e](x015e-web-guest-public-edge.md)
