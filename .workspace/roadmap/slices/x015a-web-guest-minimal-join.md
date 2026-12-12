# x015a — Web Guest 最小入室（S0 → WT → バス本線）

> **ID:** `x015a` · **slug:** `web-guest-minimal-join` · **status:** `planned` · **area:** `[client, world, relay, docs]` · **surface:** `[web]` · **depends_on:** `[x0158, x0159]`  
> **旧 ID:** `x0160`（2026-12-13 renumber）

体感 1 文: ブラウザでログインし、強い PC の Host が回す部屋に Guest として入れる。

根拠: [web-guest-transport-auth-design.md](../memo/web-guest-transport-auth-design.md) · [web-guest-slice-plan.md](../memo/web-guest-slice-plan.md)

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| S0 login → `/tokens`（ticket 付き）→ WT 1-RTT → Gateway 中継で **狭い本線**ができる（下記完了条件） | Remember Me（S1）、ブラウザ Host |
| 購読の**呼び方**はネイティブと同じ Spatial Interest／Moore 契約に寄せる。本スライスではフル Interest 網羅を必須にしない | Gateway 独自 AoI エンジン |
| gap 時の再同期は Zenoh **snapshot queryable**（assets にライブ snapshot を載せない） | WebXR、音声本線の品質 SLA |
| Room Token / `room_key` / session を Gateway に送らない | リース更新・Kick 即時（出荷門。順は Kick→リース） |
| UDP 非疎通時は接続失敗を区別できる（文言は [x015e](x015e-web-guest-public-edge.md) で磨く） | |

## 完了条件（意図的に狭い）

1. 公式スタック（または Compose）で Desktop Host + Web Guest について次が再現手順付きで通る:
   - **Intent 送信 1 回以上**
   - **frame または frame/cell 受信 1 回以上**
   - **snapshot queryable 経由の再同期 1 回以上**（gap 誘導可）
2. 否定系: 改ざん ticket、prefix 外、S2 的な refresh 永続化経路が無い。
3. architecture / 設計メモの保証表と実装が矛盾しない。
4. **フル Moore 購読網羅・音声本線・編集本線は本スライスの必須完了に含めない**（後続で拡張可）。

## 後続

- [x015b](x015b-web-guest-session-bounds.md) · [x015c](x015c-web-gateway-kick-revoke.md) → [x015d](x015d-web-guest-lease-renewal.md) · [x015e](x015e-web-guest-public-edge.md)

← [分割計画](../memo/web-guest-slice-plan.md)
