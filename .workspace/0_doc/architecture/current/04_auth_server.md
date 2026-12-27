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

**x0167**: `AuthWeb.Plugs.Cors` — `AUTH_CORS_ORIGINS`（カンマ区切り・完全一致）。未設定は CORS ヘッダなし（fail-closed）。ブラウザ Guest シェル（World Origin）向け。

**s-692**: 専用の Windows 開発 Compose は CORS を有効化せず、[World の固定ログイン中継](06_world_server.md#httpworld_webrouterex)から既存 Auth ログインを使う。この Compose の dev Auth 署名鍵は専用 volume 内に分離し、ログイン本文・SQL パラメータをログへ出さない。

```mermaid
flowchart LR
    subgraph routes["router scopes"]
        opApi["/api/v1/operator (s-966)"]
        authApi["/api/v1/auth<br/>register·login·refresh·…"]
        socialApi["/api/v1/social<br/>follow·friendship（mutate）"]
        friendsCheck["/api/v1/social/friends/check<br/>（social_read 専用 RL・s-1124）"]
        internal["/internal/v1/access<br/>world → auth"]
        well["/health · /ready · /.well-known/jwks.json"]
    end

    subgraph plugs["plugs/"]
        cors["Cors (x0167)"]
        rl["RateLimit"]
        authn["Authenticate"]
        intl["InternalToken"]
    end

    opApi --> rl
    authApi --> rl
    socialApi --> authn --> rl
    friendsCheck --> authn --> rl
    internal --> intl
```

| コントローラ | 主なドメイン |
|:---|:---|
| `controllers/auth_controller.ex` | `auth/accounts/` · `auth/operator.ex`（`/me` 自己申告運営情報・s-963） |
| `controllers/operator_controller.ex` | `auth/operator.ex`（認証不要 `GET /api/v1/operator`・IP レート制限・s-966） |
| `controllers/social_controller.ex` | `auth/social/` |
| `controllers/access_controller.ex` | `auth/access.ex`（可視性 S2S） |
| `controllers/jwks_controller.ex` | `auth/token/keys.ex` |

---

## ドメイン（`auth/`）

```mermaid
flowchart TB
    accounts["accounts/<br/>User · Refresh · Revocation · ToS"]
    operator["operator.ex<br/>運営設定・起動時検証 (s-963)"]
    social["social/<br/>Follow · Friendship"]
    token["token/keys.ex<br/>RS256 JWKS"]
    access["access.ex<br/>visibility 回答"]
    notify["world_notify/<br/>Outbox · Dispatcher"]

    accounts --> token
    social --> notify
    access --> social & accounts
```

**失効の失敗**（s-1189）: `accounts/sessions.ex` はファミリー失効・ログアウトの失敗を `error` ログに出し、ログアウトを成功として返さない。退会（`accounts/recovery.ex`）は失効に失敗したら全体を巻き戻す。保証の詳細は [auth-server.md](../auth-server.md#保証すること--しないこと)。

**外向き**: `world_notify` → world `/internal/v1/relation_changed`（関係解消時の Room key 回転トリガ）。  
**内向き**: world → `/internal/v1/access`。
