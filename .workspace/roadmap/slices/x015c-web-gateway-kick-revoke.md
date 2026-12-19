---
id: x015c
slug: web-gateway-kick-revoke
status: done
---

# x015c — Web Gateway：Kick 即時 revoke（公開前必須）

> **ID:** `x015c` · **slug:** `web-gateway-kick-revoke` · **status:** `done` · **area:** `[world, relay, docs]` · **depends_on:** `[x015a]`  
> **Issue:** [#664](https://github.com/FRICK-ELDY/alchemy/issues/664) · **旧 ID:** `x0163`（2026-12-13 renumber・出荷順でリースより前の ID に配置）

体感 1 文: 追い出された Web Guest の接続は、TTL を待たず切れる。

根拠: [web-guest-transport-auth-design.md](../memo/web-guest-transport-auth-design.md) D18 · お客さま保護 · [web-guest-slice-plan.md](../memo/web-guest-slice-plan.md) 出荷順

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| world が kick/deny 確定時、Gateway へ `revoke(room_id, sub)`（または同等）を届け、該当 WT を即 `close` し mTLS を破棄する | ネイティブ client の mTLS 瞬時 revoke（従来どおり TTL／再 Token） |
| Gateway の `(sub, room_id) → session` マップが単一の切断根拠になる | サブ秒の全世界同時到達保証 |
| 監査・メトリクスに revoke 理由を残せる | ライブ HTTP listener のプロセス結線は [x0162](x0162-web-guest-revoke-listener.md)（本スライスはリクエスト形＋ハーネス） |

## 完了条件

1. [x] kick 後、対象 Web Guest の WT が短時間で閉じ、以降の put が届かないテスト。
2. [x] 非対象セッションが巻き込まれない。
3. [x] trust-boundary / 設計メモの T7 期待と一致する。

## 実装メモ

- `protocol` `WtCloseCode::SessionRevoked`（`session_revoked`）
- `wt-gateway` `AuthGateway::revoke` / `RevokeRequest` + harness（対象 close・非対象生存・bus drop）
- `world` `GatewayNotify`（stub / HTTP best-effort）を `POST …/kick` と `PUT …/denied` 成功後に呼ぶ

## 位置づけ

**公開 Web 導線の前に必須。**  
**出荷順:** 本スライスを [x015d](x015d-web-guest-lease-renewal.md)（リース）より**先**に完了する。

← [分割計画](../memo/web-guest-slice-plan.md) · [x015a](x015a-web-guest-minimal-join.md)
