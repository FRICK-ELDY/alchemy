# AlchemyEngine — 現行実装のコード繋がり（フォルダ粒度）

> **ステータス**: コード実態ベース（`overview.md` の目標設計とは別物）  
> **対象外**: 未実装の `market-server` / Billing、インフラ運用ドキュメント、目標 Dual-AST Kernel など

コード以外は見ず、リポジトリ上のフォルダと依存・実行時接続だけを俯瞰→深掘りする。  
粒度は `overview.md` と同様に **フォルダ／クレート／`lib` 配下モジュール群** を単位にする。

---

## 読み順（浅い → 深い）

| # | 文書 | 粒度 |
|:---|:---|:---|
| 0 | 本 README（L0） | リポジトリ全体の箱 |
| 1 | [01_repo_map.md](01_repo_map.md) | トップレベルフォルダの役割と依存 |
| 2 | [02_runtime_flows.md](02_runtime_flows.md) | HTTPS / JWKS / Zenoh / IPC の実行時矢印 |
| 3 | [03_shared.md](03_shared.md) | `shared/*` Elixir 共通 |
| 4 | [04_auth_server.md](04_auth_server.md) | `auth-server/lib` |
| 5 | [05_assets_server.md](05_assets_server.md) | `assets-server/lib` |
| 6 | [06_world_server.md](06_world_server.md) | `world-server/lib` |
| 7 | [07_protocol.md](07_protocol.md) | `protocol/` |
| 8 | [08_relay.md](08_relay.md) | `relay-server/` + `relay-agent/` |
| 9 | [09_client_workspace.md](09_client_workspace.md) | `client/` Cargo workspace |
| 10 | [10_client_app.md](10_client_app.md) | `client/app/src` |
| 11 | [11_host_server.md](11_host_server.md) | `client/host-server/src` |
| 12 | [12_shared_sim.md](12_shared_sim.md) | `client/shared-sim/src` |

---

## L0 — リポジトリ全体（箱だけ）

```mermaid
flowchart TB
    classDef wire fill:#005f73,stroke:#94d2bd,color:#fff
    classDef core fill:#4e2a8e,stroke:#d0bfff,color:#fff
    classDef rust fill:#b7410e,stroke:#ffd8a8,color:#fff
    classDef shared fill:#3c096c,stroke:#e0aaff,color:#fff
    classDef edge fill:#f48120,stroke:#ffd166,color:#fff
    classDef cfg fill:#374151,stroke:#9ca3af,color:#fff

    subgraph Wire["① ワイヤ・中継 (Apache-2.0)"]
        protocol["protocol/"]:::wire
        relayServer["relay-server/<br/>(zenohd 設定)"]:::cfg
        relayAgent["relay-agent/"]:::wire
    end

    subgraph CoreElixir["② 必須コア Elixir (MPL-2.0)"]
        auth["auth-server/"]:::core
        assets["assets-server/"]:::core
        world["world-server/"]:::core
        sharedElx["shared/<br/>alchemy_*"]:::shared
    end

    subgraph CoreRust["② 必須コア Rust (MPL-2.0)"]
        clientWs["client/<br/>app · host-server · shared-sim · audio/voice 帯 · …"]:::rust
    end

    subgraph Edge["入口設定のみ"]
        edge["edge/cloudflared/"]:::edge
    end

    protocol -.->|"Cargo path"| clientWs
    protocol -.->|"Port bins"| assets & world
    sharedElx --> auth & assets & world
    relayAgent -.->|"Allocation JWT / JWKS"| world
    clientWs -->|"HTTPS"| auth & assets & world
    clientWs -->|"Zenoh"| relayServer
    edge -.->|"Tunnel 先"| auth & assets & world
```

**保証（この図）**: 実装済みトップレベル箱と主な依存矢印。  
**非保証**: デプロイトポロジ、未実装の market / billing、Cloudflare R2 本体。

---

## この地図を更新するとき

「コード実態ベース」を保つため、次を **足す・変える・消す** スライス／PR は、同じ変更でこの `current/` を更新する（ロードマップの[管理ルール](../../../roadmap/README.md#管理ルール)にも同じ条件を置いている）。

| 変更 | 更新先 |
|:---|:---|
| クレート（`client/*`・`protocol/` の bin など）の追加・削除、依存の向きの変更 | `01_repo_map.md` · `09_client_workspace.md`（または対象サービスの文書） |
| サーバの `lib` 直下モジュール群・Application の子プロセス・HTTP ルートの追加・削除 | `04`〜`06`（対象サービス） |
| `.proto` や `protocol/src` の公開モジュールの追加・削除 | `07_protocol.md` |
| 実行時経路（HTTP・Zenoh キー族・IPC・Port）の追加・変更・削除 | `02_runtime_flows.md` |

保証表（`../client.md` など）は別文書。ここは「何がどこに繋がっているか」だけを持つ。
