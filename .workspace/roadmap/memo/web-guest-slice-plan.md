# Alchemy メモ — Web Guest 実装スライス分割

* **種別**: `memo/` 実装分割（正本は各 [`../slices/x0155`…](../slices/)）
* **日付**: 2026-12-13
* **親設計**: [`web-guest-transport-auth-design.md`](web-guest-transport-auth-design.md)
* **状態**: 全スライス `planned`（Issue 起票・着手前）

---

## 依存関係

```mermaid
flowchart TB
  M["設計メモ<br/>web-guest-transport-auth-design"]
  M --> x0155["x0155 world WT ticket"]
  x0155 --> x0156["x0156 Gateway 認証骨格"]
  x0155 --> x0157["x0157 relay 案 A′"]
  x0156 --> x0158["x0158 Gateway↔zenohd Echo"]
  x0157 --> x0158
  x0155 --> x0159["x0159 SpaceTransport 契約"]
  x0158 --> x0160["x0160 最小入室"]
  x0159 --> x0160
  x0160 --> x0161["x0161 セッション境界 UX"]
  x0160 --> x0162["x0162 リース更新"]
  x0160 --> x0163["x0163 Kick 即時"]
  x0160 --> x0164["x0164 公開入口"]
```

| 波 | スライス | 目的 | 公開前必須 |
|:---|:---|:---|:---|
| **A 契約** | [x0155](../slices/x0155-world-wt-ticket-issue.md) | ticket claim / `wt_endpoint` | — |
| **A 認証** | [x0156](../slices/x0156-wt-gateway-auth-skeleton.md) · [x0157](../slices/x0157-relay-wt-ticket-allocate.md) | 1-RTT・T1・案 A′ | — |
| **B 中継** | [x0158](../slices/x0158-wt-gateway-zenoh-echo.md) | mTLS + Stream/Datagram Echo | — |
| **C クライアント** | [x0159](../slices/x0159-web-space-transport-contract.md) · [x0160](../slices/x0160-web-guest-minimal-join.md) · [x0161](../slices/x0161-web-guest-session-bounds.md) | 契約実装・入室・二重タブ | — |
| **D 出荷門** | [x0162](../slices/x0162-web-guest-lease-renewal.md) · [x0163](../slices/x0163-web-gateway-kick-revoke.md) · [x0164](../slices/x0164-web-guest-public-edge.md) | リース・Kick・CSP/UDP | **はい** |

W1（オフライン Dash）は [`../web_surface_plan.md`](../web_surface_plan.md) 側。本鎖と**並行可・依存なし**。

---

## 1 PR = 1 スライスの目安

| スライス | 主変更境界 |
|:---|:---|
| x0155 | `world-server`（+ 必要なら protocol テストベクタ） |
| x0156 | 新規 `wt-gateway/`（または `relay-agent` 隣接クレート）認証のみ |
| x0157 | `relay-agent` allocate |
| x0158 | Gateway + zenoh 結線 |
| x0159 | `client-core` / wasm adapter（描画入室は次） |
| x0160 | wasm 配布シェル + Join 縦切り |
| x0161 | Browser locks + HB UX |
| x0162 | world/Gateway/Browser リース |
| x0163 | world→Gateway revoke |
| x0164 | 静的ホストヘッダ・診断 UI |

新規依存（`wtransport` 等）は **着手前に人承認**（guardrails）。

---

## 起票

現行ロードマップ規則では新規スライスは GitHub Issue と対応づける。着手時に Issue を切り、必要なら `slices/<領域>/s-<Issue>-…` へ移すか、本 `x0155`… を ID として維持する（既存 `xNNNN` 継続方針）。

← [`web-guest-transport-auth-design.md`](web-guest-transport-auth-design.md) · [`../web_surface_plan.md`](../web_surface_plan.md)
