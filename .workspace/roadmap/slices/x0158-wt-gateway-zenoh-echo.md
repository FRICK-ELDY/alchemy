---
id: x0158
slug: wt-gateway-zenoh-echo
status: done
---

# x0158 — WT Gateway↔zenohd：案 A′ 結線と Stream/Datagram Echo

> **ID:** `x0158` · **slug:** `wt-gateway-zenoh-echo` · **status:** `done` · **area:** `[relay, docs]` · **depends_on:** `[x0156, x0157]` · **issue:** [#656](https://github.com/FRICK-ELDY/alchemy/issues/656)

体感 1 文: ブラウザからのバイトが、正しい部屋のバスにだけ往復する。

根拠: [web-guest-transport-auth-design.md](../memo/web-guest-transport-auth-design.md) D3d / D11 / **D19** · [web-guest-slice-plan.md](../memo/web-guest-slice-plan.md)

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 認証後に [x0157](x0157-relay-wt-ticket-allocate.md) で mTLS し、zenohd（**同居・loopback 前提**）へ接続する | CDN エッジ配備 |
| WT↔Zenoh で **制御専用 Stream** と Datagram の Echo（または固定テストキー）が prefix 内のみ通る | 本番 Intent/Frame 意味論（[x015a](x015a-web-guest-minimal-join.md)） |
| Echo は設計メモ **§5.1 / protocol kind 規則に沿ったハーネス**で往復する（**単一 Reliable に全部押し込みは不合格**） | |
| prefix 外 put/sub は拒否。host generation 変化で WT を切らない | リース更新（[x015d](x015d-web-guest-lease-renewal.md)） |
| `allowPooling` 相当の接続共有をしない（1 WT = 1 mTLS） | ブラウザ wasm UI |

## 完了条件

1. 統合テスト（または Compose）で ticket → allocate → Echo 往復が緑。
2. 別 `wire_cap` / 別 `room_id` への中継が失敗する。
3. 配備文書に「zenohd 同居・CDN 不可」を明記。
4. **protocol（または x0159 と同定義）の kind／フレームに従うテストクライアント／ハーネス**で、control と Datagram（または uni Stream）が区別されて往復する。

## 実装メモ

- protocol: [`space_transport`](../../../protocol/src/space_transport.rs)（kind→carriage + Echo キー）
- Gateway: [`wt-gateway/`](../../../wt-gateway/) `bridge` / `room_bus` / `http_allocate` / `zenoh_open`
- 依存: `zenoh = "1.10"`（人承認 2026-12-13）；CSR は OpenSSL CLI（`rcgen` なし）

## 後続

- [x015a](x015a-web-guest-minimal-join.md)

← [分割計画](../memo/web-guest-slice-plan.md) · [x0156](x0156-wt-gateway-auth-skeleton.md) · [x0157](x0157-relay-wt-ticket-allocate.md)
