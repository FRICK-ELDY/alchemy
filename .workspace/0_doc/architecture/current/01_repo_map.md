# L1 — トップレベルフォルダ地図

[← README](README.md) · [次: 実行時フロー →](02_runtime_flows.md)

トップレベルの役割と、フォルダ間の主な `mix` / Cargo パス依存を置く。

## フォルダ役割

| パス | 中身 | ライセンス層 |
|:---|:---|:---|
| `protocol/` | Protobuf・Rust ワイヤクレート・Port 用バイナリ | Apache-2.0 |
| `relay-server/` | zenohd 用設定 | Apache-2.0 |
| `relay-agent/` | Allocation Token / WT ticket（案 A′・x0157）検証・短命 mTLS 証明書発行・拠点 CCU 収容上限 QoS（s-1118） | Apache-2.0 |
| `wt-gateway/` | WebTransport Gateway（1-RTT 認証・Echo・狭い join・feature `live-wt` x0156/x0158/x015a/x015f） | Apache-2.0 |
| `auth-server/` | 認証・社交・JWKS | MPL-2.0 |
| `assets-server/` | CAS・Drive・VCS・SpawnTicket・`equipped_avatar` プロフィール永続化（s-1155）・連合外部読取境界（s-1116） | MPL-2.0 |
| `world-server/` | 部屋の管理・Room Token・Verifier フック・モデレーション・案内の連合（s-1115）・マルチリレー選択（s-1118） | MPL-2.0 |
| `shared/` | Elixir 共通パッケージ | MPL-2.0 |
| `client/` | Cargo workspace（親 client・子 host-server・共有クレート） | MPL-2.0 |
| `ai-server/` | Optional Profile・任意起動の AI 共同制作サービス（Mock / Rust Port バックエンド・外部 Hex 依存なし・標準構成から未参照） | MPL-2.0 |
| `ai-inference/` | Optional Profile・Pure Rust CPU ローカル推論ワーカー単体バイナリ（Linux x86_64・`candle` CPU・Landlock/seccomp/setrlimit・標準構成から未参照） | MPL-2.0 |
| `tools/` | エディタ連携ツール群（`unity-alchemy-exporter/`: Modular Avatar / NDMF 対応 Unity アバター `.glb`＋`ALCHEMY_avatar` v1 エクスポーター・スキーマ・共有テストベクタ・s-1156） | MPL-2.0 |
| `edge/` | cloudflared 設定例（HTTPS Tunnel）。Web Guest 静的入口ヘッダは `client/web-guest/static/`（x015e） | — |

## ビルド時依存（提供側 → 利用側）

```mermaid
flowchart LR
    proto["protocol/"] -->|"Cargo path"| client["client/"]
    proto -->|"Cargo path"| wtGw["wt-gateway/"]
    proto -->|"Cargo path"| relayAgent["relay-agent/"]
    shared["shared/"] -->|"mix path"| auth["auth-server/"]
    shared -->|"mix path"| assets["assets-server/"]
    shared -->|"mix path"| world["world-server/"]
```

個別の取り込み先は [Elixir 共通パッケージ](03_shared.md) と [クライアントのクレート依存](09_client_workspace.md) に置く。Elixir から `protocol` のバイナリを呼ぶ Port や、`relay-agent` / `wt-gateway` が `world-server` の JWKS を読む接続はビルド依存ではなく、[実行時フロー](02_runtime_flows.md)を参照。
