---
id: x0159
slug: web-space-transport-contract
status: done
---

# x0159 — Web SpaceTransport 契約（kind 規則・protocols）

> **ID:** `x0159` · **slug:** `web-space-transport-contract` · **status:** `done` · **area:** `[client, protocol, docs]` · **depends_on:** `[x0155]` · **issue:** [#658](https://github.com/FRICK-ELDY/alchemy/issues/658)
>
> ソフト依存: [x0158](x0158-wt-gateway-zenoh-echo.md) の `space_transport` 正本・Echo ハーネス（同一ベクタを Gateway が消費）

体感 1 文: 音声と編集が同じ一本の Reliable に詰まらない契約が、コードとテストに固定される。

根拠: [web-guest-transport-auth-design.md](../memo/web-guest-transport-auth-design.md) D11 / D17 / **D19–D20**

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| **D11 kind → Stream/Datagram 規則の定義は `protocol/` が正本**。`SpaceTransport`（または同等）はそれを**実行**する。**control 専用 Stream**。署名済み frame は **分割しない**（≤ maxDatagramSize は Datagram、超は uni Stream） | 実入室 UI・Host |
| `protocols` で protocol pin / 認証モードを交渉するクライアント側 API（識別子は protocol 定数） | Gateway 側の拒否 UI 文言（[x015e](x015e-web-guest-public-edge.md)） |
| `maxDatagramSize` を定数にせず読み取る。超過 write の黙殺を検出するカウンタまたはテスト | WebGPU 描画・WebXR |
| ネイティブ Interest / gap→snapshot と同型の**呼び出し契約**をコメントまたは型で示す | Gateway 独自 AoI |
| Web 専用 framing／kind 番号を client に生やさない。**新規 kind は protocol PR が先** | native `client/app` の Zenoh 直叩き全面切替（後続可・D20） |

## 完了条件

1. kind 誤用（control を Datagram、巨大 frame を無検査 Datagram）を拒否またはテストで捕捉（**protocol 定義／ベクタと一致**）。
2. wasm32 ビルドが CI で通る（既存ゲートに載せるか本スライスで追加）。
3. 設計メモ §5.1 と実装が一致する。
4. x0158 が参照できるよう、制御／Datagram 規則が protocol（または明示パス）から辿れる。

## 実装メモ

- protocol: [`space_transport`](../../../protocol/src/space_transport.rs) + [`testdata/space_transport/vectors.json`](../../../protocol/testdata/space_transport/vectors.json)
- client-core: [`wt_space`](../../../client/client-core/src/wt_space.rs)（`PathLimits` / `protocols` / carriage 実行 / Datagram 黙殺カウンタ / `SnapshotOnGapRequest`）
- wasm32: 既存 `rust-ci.yml` `ui-core-wasm-check` の `alchemy-client-core` ゲート

## 後続

- [x015a](x015a-web-guest-minimal-join.md) ·（ソフト）[x0158](x0158-wt-gateway-zenoh-echo.md) ハーネス

← [分割計画](../memo/web-guest-slice-plan.md) · [x0155](x0155-world-wt-ticket-issue.md)
