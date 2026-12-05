# L3 — `world-server/`

[← assets-server](05_assets_server.md) · [次: protocol →](07_protocol.md)

```
world-server/
├── lib/world/         # 部屋・Token・Verifier・Zenoh・Seal …
├── lib/world_web/     # HTTP
├── config/
└── priv/
```

---

## `lib` 二層と外部接続

```mermaid
flowchart TB
    classDef web fill:#1d3557,stroke:#a8dadc,color:#fff
    classDef dom fill:#4e2a8e,stroke:#d0bfff,color:#fff
    classDef guard fill:#1b4332,stroke:#74c69d,color:#fff

    subgraph web["world_web/"]
        router["router.ex"]:::web
        roomCtrl["controllers/room_controller.ex"]:::web
        relCtrl["controllers/relation_controller.ex"]:::web
        plugs["plugs/"]:::web
    end

    subgraph dom["world/"]
        rooms["rooms/"]:::dom
        token["token/ · allocation_token · mtls_issuer"]:::dom
        net["network/zenoh/"]:::dom
        ver["verifier/"]:::guard
        seal["manifest_seal* · host_attestation"]:::dom
        auth["auth/ · assets/ · auth_access"]:::dom
    end

    authSrv["auth-server"]
    assetsSrv["assets-server"]
    zenohd["relay-server"]
    protoBin["protocol/manifest-seal-hash"]

    router --> roomCtrl & relCtrl --> plugs --> dom
    auth -->|"JWKS / access S2S"| authSrv
    auth -->|"SpawnTicket JWKS"| assetsSrv
    net --> zenohd
    seal --> protoBin
```

---

## HTTP（`world_web/router.ex`）

```mermaid
flowchart TB
    subgraph userJwt["Bearer User JWT"]
        roomsCRUD["GET/POST /rooms<br/>tokens · visibility · eligible_hosts<br/>denied · kick · handover · takeover<br/>room_key/rotate"]
    end

    subgraph roomTok["Bearer Room Token（+ PoP あり）"]
        hostKeys["POST host_keys · manifest_seal"]
        scene["GET scene · POST/DELETE scene/entries<br/>POST scene/save"]
        overlay["POST/DELETE overlay/entries"]
        place["POST place_read · GET place_hashes<br/>GET room_key_epoch"]
    end

    subgraph internal["Internal Token"]
        rel["POST /internal/v1/relation_changed"]
    end

    well["/health · /ready · jwks"]
```

---

## ドメイン深掘り（`world/`）

```mermaid
flowchart TB
    subgraph roomsPkg["rooms/"]
        catalog["catalog · room · scene"]
        lease["lease · HostLeaseSweeper"]
        keys["room_key · RoomKeyRotator · grace"]
        internalR["internal.ex"]
    end

    subgraph trustGate["門番"]
        token["token/keys.ex<br/>Room Token RS256"]
        seal["manifest_seal.ex<br/>+ ManifestSealHash.Worker"]
        attest["host_attestation.ex"]
        spawn["spawn_ticket.ex<br/>assets JWT 消費"]
        ver["verifier/<br/>RippleEngine Behaviour<br/>NoopRippleEngine"]
        pop["http_pop/"]
    end

    subgraph net["network/zenoh/"]
        adapter["adapter.ex"]
        zenohex["zenohex_adapter.ex"]
        stub["local_stub_adapter.ex"]
    end

    subgraph s2s["他サーバ"]
        authJ["auth/jwks · verify"]
        assetsJ["assets/jwks"]
        access["auth_access.ex"]
        relEv["relation_events.ex"]
    end

    roomsPkg --> trustGate
    trustGate --> s2s
    token --> mtls["mtls_issuer.ex"]
    token --> alloc["allocation_token.ex"]
    adapter --> zenohex & stub
    ver -->|"verify_ripple/3 フック"| roomsPkg
```

### Verifier（OSS 境界）

| 置く | 置かない |
|:---|:---|
| `verifier/ripple_engine.ex` Behaviour | ライブ Frame Spot-Check |
| `noop_ripple_engine.ex` デフォルト | Proprietary 閾値ヒューリスティック |
| schema / ManifestSeal / サイズ門番 | |

---

## Application 子ども（起動時の箱）

`world/application.ex` が並べる主な子:

```mermaid
flowchart LR
    repo["Repo"]
    keys["Token.Keys"]
    authJ["Auth.Jwks"]
    assetsJ["Assets.Jwks"]
    placeH["PlaceHashes"]
    rotator["RoomKeyRotator"]
    sweeper["HostLeaseSweeper"]
    sealPool["ManifestSealHash Partitioner"]
    zenoh["Zenoh Adapter"]
    ep["WorldWeb.Endpoint"]
    metrics["Metrics.Server"]

    repo & keys & authJ & assetsJ & placeH & rotator & sweeper & sealPool & zenoh & metrics & ep
```
