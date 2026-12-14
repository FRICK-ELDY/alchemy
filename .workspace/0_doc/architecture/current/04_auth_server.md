# L3 — `auth-server/`

[← shared](03_shared.md) · [次: assets-server →](05_assets_server.md)

```
auth-server/
├── lib/auth/          # ドメイン（Ash / Token / Social / Notify）
├── lib/auth_web/      # HTTP（Router / Controllers / Plugs）
├── config/
└── priv/              # migrations 等
```

---

## `lib` 二層

```mermaid
flowchart TB
    classDef web fill:#1d3557,stroke:#a8dadc,color:#fff
    classDef dom fill:#4e2a8e,stroke:#d0bfff,color:#fff

    subgraph web["auth_web/"]
        router["router.ex"]:::web
        ctrl["controllers/"]:::web
        plugs["plugs/"]:::web
    end

    subgraph dom["auth/"]
        accounts["accounts/"]:::dom
        social["social/"]:::dom
        token["token/"]:::dom
        notify["world_notify/"]:::dom
        metrics["metrics/"]:::dom
    end

    router --> ctrl --> plugs
    ctrl --> accounts & social & token
    social --> notify
    notify -->|"HTTP S2S"| world["world-server<br/>/internal/v1/relation_changed"]
```

---

## HTTP 面（`auth_web/`）

**x0167**: `AuthWeb.Plugs.Cors` — `AUTH_CORS_ORIGINS`（カンマ区切り・完全一致）。未設定は CORS ヘッダなし（fail-closed）。ブラウザ Guest シェル（world Origin）向け。login プロキシはしない。

```mermaid
flowchart LR
    subgraph routes["router scopes"]
        authApi["/api/v1/auth<br/>register·login·refresh·…"]
        socialApi["/api/v1/social<br/>follow·friendship"]
        internal["/internal/v1/access<br/>world → auth"]
        well["/health · /ready · /.well-known/jwks.json"]
    end

    subgraph plugs["plugs/"]
        cors["Cors (x0167)"]
        rl["RateLimit"]
        authn["Authenticate"]
        intl["InternalToken"]
    end

    authApi --> rl
    socialApi --> authn --> rl
    internal --> intl
```

| コントローラ | 主なドメイン |
|:---|:---|
| `controllers/auth_controller.ex` | `auth/accounts/` |
| `controllers/social_controller.ex` | `auth/social/` |
| `controllers/access_controller.ex` | `auth/access.ex`（可視性 S2S） |
| `controllers/jwks_controller.ex` | `auth/token/keys.ex` |

---

## ドメイン（`auth/`）

```mermaid
flowchart TB
    accounts["accounts/<br/>User · Refresh · Revocation · ToS"]
    social["social/<br/>Follow · Friendship"]
    token["token/keys.ex<br/>RS256 JWKS"]
    access["access.ex<br/>visibility 回答"]
    notify["world_notify/<br/>Outbox · Dispatcher"]

    accounts --> token
    social --> notify
    access --> social & accounts
```

**外向き**: `world_notify` → world `/internal/v1/relation_changed`（関係解消時の Room key 回転トリガ）。  
**内向き**: world → `/internal/v1/access`。
