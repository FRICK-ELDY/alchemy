# x0159 — Web SpaceTransport 契約（kind 規則・protocols）

> **ID:** `x0159` · **slug:** `web-space-transport-contract` · **status:** `planned` · **area:** `[client, docs]` · **depends_on:** `[x0155]`

体感 1 文: 音声と編集が同じ一本の Reliable に詰まらない契約が、コードとテストに固定される。

根拠: [web-guest-transport-auth-design.md](../memo/web-guest-transport-auth-design.md) D11 / D17

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `SpaceTransport`（または同等）が kind → Stream/Datagram 規則を実装する。**control 専用 Stream**。署名済み frame は **分割しない**（≤ maxDatagramSize は Datagram、超は uni Stream） | 実入室 UI・Host |
| `protocols` で protocol pin / 認証モードを交渉するクライアント側 API | Gateway 側の拒否 UI 文言（[x0164](x0164-web-guest-public-edge.md)） |
| `maxDatagramSize` を定数にせず読み取る。超過 write の黙殺を検出するカウンタまたはテスト | WebGPU 描画・WebXR |
| ネイティブ Interest / gap→snapshot と同型の**呼び出し契約**をコメントまたは型で示す | Gateway 独自 AoI |

## 完了条件

1. kind 誤用（control を Datagram、巨大 frame を無検査 Datagram）を拒否またはテストで捕捉。
2. wasm32 ビルドが CI で通る（既存ゲートに載せるか本スライスで追加）。
3. 設計メモ §5.1 と実装が一致する。

## 後続

- [x0160](x0160-web-guest-minimal-join.md)

← [分割計画](../memo/web-guest-slice-plan.md) · [x0155](x0155-world-wt-ticket-issue.md)
