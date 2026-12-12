# x0160 — Web Guest 最小入室（S0 → WT → バス本線）

> **ID:** `x0160` · **slug:** `web-guest-minimal-join` · **status:** `planned` · **area:** `[client, world, relay, docs]` · **surface:** `[web]` · **depends_on:** `[x0158, x0159]`

体感 1 文: ブラウザでログインし、強い PC の Host が回す部屋に Guest として入れる。

根拠: [web-guest-transport-auth-design.md](../memo/web-guest-transport-auth-design.md) · [web-guest-slice-plan.md](../memo/web-guest-slice-plan.md)

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| S0 login → `/tokens`（ticket 付き）→ WT 1-RTT → Gateway 中継で **Intent 送信と frame/cell 受信**（または同等の最小本線）ができる | Remember Me（S1）、ブラウザ Host |
| 購読は **ネイティブと同じ Spatial Interest／Moore** を踏襲。gap 時は Zenoh **snapshot queryable**（assets にライブ snapshot を載せない） | Gateway 独自 AoI エンジン |
| Room Token / `room_key` / session を Gateway に送らない | WebXR、音声本線の品質 SLA |
| UDP 非疎通時は接続失敗を区別できる（文言は [x0164](x0164-web-guest-public-edge.md) で磨く） | リース更新・Kick 即時（次スライス） |

## 完了条件

1. 公式スタック（または Compose）で Desktop Host + Web Guest の最小同期デモが再現手順付きで通る。
2. 否定系: 改ざん ticket、prefix 外、S2 的な refresh 永続化経路が無い。
3. architecture / 設計メモの保証表と実装が矛盾しない。

## 後続

- [x0161](x0161-web-guest-session-bounds.md) · [x0162](x0162-web-guest-lease-renewal.md) · [x0163](x0163-web-gateway-kick-revoke.md) · [x0164](x0164-web-guest-public-edge.md)

← [分割計画](../memo/web-guest-slice-plan.md)
