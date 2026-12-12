# x0158 — WT Gateway↔zenohd：案 A′ 結線と Stream/Datagram Echo

> **ID:** `x0158` · **slug:** `wt-gateway-zenoh-echo` · **status:** `planned` · **area:** `[relay, docs]` · **depends_on:** `[x0156, x0157]`

体感 1 文: ブラウザからのバイトが、正しい部屋のバスにだけ往復する。

根拠: [web-guest-transport-auth-design.md](../memo/web-guest-transport-auth-design.md) D3d / D11 · [web-guest-slice-plan.md](../memo/web-guest-slice-plan.md)

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 認証後に [x0157](x0157-relay-wt-ticket-allocate.md) で mTLS し、zenohd（**同居・loopback 前提**）へ接続する | CDN エッジ配備 |
| WT↔Zenoh で **制御専用 Stream** と Datagram の Echo（または固定テストキー）が prefix 内のみ通る | 本番 Intent/Frame 意味論（[x0160](x0160-web-guest-minimal-join.md)） |
| prefix 外 put/sub は拒否。host generation 変化で WT を切らない | リース更新（[x0162](x0162-web-guest-lease-renewal.md)） |
| `allowPooling` 相当の接続共有をしない（1 WT = 1 mTLS） | ブラウザ wasm UI |

## 完了条件

1. 統合テスト（または Compose）で ticket → allocate → Echo 往復が緑。
2. 別 `wire_cap` / 別 `room_id` への中継が失敗する。
3. 配備文書に「zenohd 同居・CDN 不可」を明記。

## 後続

- [x0160](x0160-web-guest-minimal-join.md)

← [分割計画](../memo/web-guest-slice-plan.md) · [x0156](x0156-wt-gateway-auth-skeleton.md) · [x0157](x0157-relay-wt-ticket-allocate.md)
