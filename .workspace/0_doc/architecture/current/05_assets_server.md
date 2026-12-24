# L3 — `assets-server/`

[← auth-server](04_auth_server.md) · [次: world-server →](06_world_server.md)

```
assets-server/
├── lib/assets/        # CAS / VCS / Quota / Quarantine / Drive …
├── lib/assets_web/    # HTTP
├── config/
└── priv/
```

---

## `lib` 二層と外部

```mermaid
flowchart TB
    classDef web fill:#1d3557,stroke:#a8dadc,color:#fff
    classDef dom fill:#2d6a4f,stroke:#b7e4c7,color:#fff
    classDef ext fill:#b7410e,stroke:#ffd8a8,color:#fff

    subgraph web["assets_web/"]
        router["router.ex"]:::web
        ctrl["controllers/"]:::web
        plugs["plugs/AuthenticateUser · RateLimit"]:::web
    end

    subgraph dom["assets/"]
        blobs["blobs/ · cas/"]:::dom
        drive["drive/"]:::dom
        vcs["vcs/ · vcs_object/"]:::dom
        quota["quota/"]:::dom
        q["quarantine/"]:::dom
        spawn["spawn_ticket/"]:::dom
        auth["auth/ · world/"]:::dom
        blake["blake3/"]:::dom
    end

    protoBins["protocol bins<br/>blake3-hash · vcs-object"]:::ext
    authSrv["auth-server JWKS"]
    worldSrv["world-server JWKS"]

    router --> ctrl --> plugs --> dom
    blake --> protoBins
    vcs --> protoBins
    auth -->|"User JWT"| authSrv
    auth -->|"PlaceRead 等"| worldSrv
```

---

## HTTP（`assets_web/router.ex`）

```mermaid
flowchart LR
    blobsR["GET/POST /api/v1/blobs<br/>POST /inventory/blobs"]
    driveR["GET /drive/nodes<br/>POST take_out / put_back"]
    quotaR["GET /quota"]
    ticketR["POST /spawn_tickets"]
    vcsR["POST /drive/nodes/:node_id/promote_vcs<br/>POST /vcs/repos/:id/negotiate|push"]
    opPub["GET /api/v1/operator（認証不要・IP RL・s-966）"]
    well["/health · /ready · jwks"]

    blobsR & driveR & quotaR & ticketR & vcsR --> userAuth["plugs/AuthenticateUser"]
```

| コントローラ | ドメインフォルダ |
|:---|:---|
| `blob_controller` | `blobs/` + `cas/` + `quarantine/` + `quota/` |
| `drive_controller` | `drive/` |
| `quota_controller` | `quota/` |
| `spawn_ticket_controller` | `spawn_ticket/` |
| `vcs_controller` | `vcs/` + `vcs_object/` |
| `operator_controller` | `operator.ex`（認証不要 `GET /api/v1/operator`・IP レート制限・s-966） |

---

## ドメイン深掘り（`assets/`）

```mermaid
flowchart TB
    subgraph writePath["書込ゲート"]
        q["quarantine/<br/>Worker Behaviour<br/>HeaderCheck / Noop"]
        quota["quota/<br/>Ledger · Reservation · Reaper"]
        pushGate["vcs/push_gate.ex"]
    end

    subgraph store["永続・CAS"]
        cas["cas/<br/>Backend · Local · S3"]
        blobs["blobs/<br/>CasObject · Grant · Ref"]
        vcs["vcs/<br/>Repo · Commit · Ref<br/>cert.ex（facade）+ cert/（issuance · verify）<br/>push.ex（facade）+ push/（validation · writer）"]
        drive["drive/node.ex"]
    end

    subgraph tickets["権利トークン"]
        spawn["spawn_ticket/<br/>assets 署名 JWT"]
        keys["spawn_ticket/keys.ex"]
    end

    subgraph ports["Port ワーカ"]
        blake["blake3/worker.ex"]
        vcsObj["vcs_object/worker.ex"]
    end

    q --> blobs
    quota --> blobs & vcs
    pushGate --> vcs
    blobs --> cas
    vcs --> cas & blake & vcsObj
    spawn --> keys
```

**置いてあるもの**: ヘッダ検疫 Behaviour・CAS・Spatial VCS・SpawnTicket。  
**置いていないもの**（ライセンス境界）: pgvector / 知覚ハッシュ閾値（別リポ Proprietary）。
