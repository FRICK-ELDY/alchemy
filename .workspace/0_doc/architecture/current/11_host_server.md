# L4 — `client/host-server/src`

[← client/app](10_client_app.md) · [次: shared-sim →](12_shared_sim.md)

子プロセス（ヘッドレス空間ホスト）。

```
host-server/src/
├── main.rs · host_loop.rs · host_ipc.rs · host_control.rs
├── room_token/          # JWT / JWKS / PoP / seal
├── network_worker/      # Zenoh 配信
│   └── publish/         # room · cell · lod
├── sim/                 # epoch · mvcc · grab · resume
├── live_edit.rs · edit.rs · inventory_* · kick_evict …
└── sim_backend.rs · sim_state.rs · wire_tick.rs …
```

---

## モジュール大枠

```mermaid
flowchart TB
    main["main.rs"]
    loop["host_loop.rs"]
    ipc["host_ipc.rs<br/>親 client 制御"]

    subgraph authN["room_token/"]
        verify["verify · jwks · http · http_pop_client"]
        cred["credential_* · auth_broker"]
        seal["seal_cache · room_scene"]
    end

    subgraph net["network_worker/"]
        coord["coordinator · coalesce"]
        pub_["publish/ room · cell · lod"]
    end

    subgraph simLayer["シミュレーション"]
        backend["sim_backend.rs"]
        simMod["sim/ epoch · mvcc · grab"]
        shared["alchemy-shared-sim"]
        tick["wire_tick · pose_delta · control_rate"]
    end

    subgraph spaceOps["空間操作"]
        edit["edit · live_edit"]
        inv["inventory_spawn · inventory_despawn"]
        kick["kick_evict · presence · session"]
    end

    main --> loop & ipc
    loop --> authN & net & simLayer & spaceOps
    backend --> shared & simMod
    net -->|"zenoh-connect"| zenohd["relay-server"]
    authN -->|"HTTPS + PoP"| world["world-server"]
```

---

## `room_token/` 深掘り

```mermaid
flowchart LR
    http["http.rs<br/>world API クライアント"]
    pop["http_pop_client.rs"]
    jwks["jwks.rs"]
    verify["verify.rs"]
    broker["auth_broker.rs"]
    credW["credential_worker.rs"]
    chain["credential_chain.rs"]
    seal["seal_cache.rs"]
    scene["room_scene.rs"]

    broker --> credW --> chain
    chain --> http & pop & jwks & verify
    verify --> seal & scene
```

Room Token / ManifestSeal / host key はすべて **world-server** 起点。SpawnTicket 検証は world 側で assets JWKS を見る。

---

## `network_worker/publish/`

```mermaid
flowchart TB
    mod["publish/mod.rs"]
    room["room.rs — Room 主系列 frame"]
    cell["cell.rs — Spatial Interest（opt-in）"]
    lod["lod.rs"]

    mod --> room & cell & lod
    room & cell -->|"RenderFrame AEAD"| protocol["alchemy-protocol"]
```

---

## 親との境界

| 経路 | モジュール |
|:---|:---|
| spawn / ready `ipc=` | `main` + 親 `host_supervisor` |
| loopback IPC | `host_ipc` ↔ protocol `host_ipc` |
| 制御プレーン JSON | `host_control` · inventory_* · kick |
| Zenoh データ面 | `network_worker`（親の `bus` と対向） |
