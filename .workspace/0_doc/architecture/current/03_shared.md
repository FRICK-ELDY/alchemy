# L3 — `shared/`（Elixir 共通）

[← 実行時フロー](02_runtime_flows.md) · [次: auth-server →](04_auth_server.md)

```
shared/
├── alchemy_auth_client/   # JWKS キャッシュ + User JWT 検証
├── alchemy_client_ip/     # 信頼できるクライアント IP 抽出
└── alchemy_rate_limit/    # IP×sub バケット型レート制限
```

---

## パッケージ関係

```mermaid
flowchart TB
    classDef shared fill:#3c096c,stroke:#e0aaff,color:#fff
    classDef elx fill:#4e2a8e,stroke:#d0bfff,color:#fff

    ac["alchemy_auth_client<br/>Jwks · Verify"]:::shared
    cip["alchemy_client_ip"]:::shared
    rl["alchemy_rate_limit"]:::shared

    auth["auth-server"]:::elx
    assets["assets-server"]:::elx
    world["world-server"]:::elx

    cip --> auth & assets & world
    rl --> auth & assets & world
    ac --> assets & world
```

三パッケージは **互いに path 依存しない**。各サーバの Plug / Auth モジュールから個別に呼ばれる。

---

## サーバ内での利用箇所（フォルダ対応）

| shared | auth-server | assets-server | world-server |
|:---|:---|:---|:---|
| `alchemy_client_ip` | `lib/auth_web/client_ip.ex` | `lib/assets_web/client_ip.ex` | `lib/world_web/client_ip.ex` |
| `alchemy_rate_limit` | `lib/auth/rate_limit.ex` + Plug | `lib/assets/rate_limit.ex` + Plug | `lib/world/rate_limit.ex` + Plug |
| `alchemy_auth_client` | — | `lib/assets/auth/{jwks,verify}.ex` | `lib/world/auth/{jwks,verify}.ex` |

```mermaid
flowchart LR
    subgraph assets_server["assets-server/lib"]
        aAuth["assets/auth/"]
        aWeb["assets_web/plugs/"]
    end
    subgraph world_server["world-server/lib"]
        wAuth["world/auth/"]
        wWeb["world_web/plugs/"]
    end

    ac["shared/alchemy_auth_client"] --> aAuth & wAuth
    cip["shared/alchemy_client_ip"] --> aWeb & wWeb
    rl["shared/alchemy_rate_limit"] --> aWeb & wWeb
```
