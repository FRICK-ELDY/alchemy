# L2 — 実行時の繋がり（フォルダ間）

[← リポジトリ地図](01_repo_map.md) · [次: shared →](03_shared.md)

ビルド依存ではなく、**プロセスが実際に話す経路**。

---

## 全体（HTTPS + Zenoh + IPC）

```mermaid
flowchart TB
    classDef elx fill:#4e2a8e,stroke:#d0bfff,color:#fff
    classDef rust fill:#b7410e,stroke:#ffd8a8,color:#fff
    classDef wire fill:#005f73,stroke:#94d2bd,color:#fff
    classDef cfg fill:#374151,stroke:#9ca3af,color:#fff

    client["client/app<br/>(親プロセス)"]:::rust
    host["client/host-server<br/>(子プロセス)"]:::rust
    auth["auth-server"]:::elx
    assets["assets-server"]:::elx
    world["world-server"]:::elx
    zenohd["relay-server<br/>(zenohd)"]:::cfg
    agent["relay-agent"]:::wire

    client -->|"① HTTPS JWT / social"| auth
    client -->|"② HTTPS blobs / drive / VCS / spawn_tickets"| assets
    client -->|"③ HTTPS rooms / tokens / scene / place_read"| world
    host -->|"④ HTTPS Room Token 経路<br/>host_keys · seal · scene · PoP"| world
    host -->|"⑤ JWKS 取得"| world
    host -->|"⑥ SpawnTicket / Place 関連で JWKS"| assets

    auth -->|"⑦ S2S internal<br/>/internal/v1/relation_changed"| world
    world -->|"⑧ S2S internal<br/>/internal/v1/access"| auth
    world -->|"⑨ JWKS fetch"| auth
    world -->|"⑩ JWKS fetch (SpawnTicket)"| assets
    assets -->|"⑪ JWKS fetch"| auth
    assets -->|"⑫ JWKS fetch (PlaceRead 等)"| world

    client -->|"⑬ spawn / loopback IPC"| host
    client <-->|"⑭ Zenoh Session<br/>(zenoh-connect)"| zenohd
    host <-->|"⑮ Zenoh Publish/Sub<br/>frame · intent · edit …"| zenohd
    world <-->|"⑯ zenohex アダプタ"| zenohd
    client & host -.->|"⑰ RELAY_ALLOCATE_URL<br/>短命 mTLS"| agent
    agent -->|"⑱ JWKS / Allocation Token 検証"| world
```

---

## 認証・権限チェーン（誰が何の鍵を見るか）

```mermaid
flowchart LR
    auth["auth-server<br/>User JWT + JWKS"]
    assets["assets-server<br/>Bearer User JWT"]
    world["world-server<br/>User JWT / Room Token / seals"]
    host["host-server"]
    client["client/app"]
    agent["relay-agent"]

    auth -->|"JWKS"| assets & world & client
    world -->|"Room Token + ManifestSeal + host_keys"| host & client
    assets -->|"SpawnTicket JWT"| world
    world -->|"Allocation Token"| client & host
    client & host -->|"Allocation Token + CSR"| agent
    agent -->|"world JWKS"| world
```

---

## ルーム同期パス（Zenoh トピックは protocol 契約）

```mermaid
flowchart TB
    host["host-server<br/>network_worker / sim"]
    zenohd["relay-server (zenohd)"]
    clients["client/app<br/>bus/*"]
    world["world-server<br/>network/zenoh"]

    host -->|"RenderFrame / Presence / Manifest<br/>(Room-key AEAD)"| zenohd
    clients -->|"InputEvent / Edit / liveliness"| zenohd
    zenohd --> clients
    zenohd --> host
    world -.->|"監視・制御用アダプタ<br/>(ZenohexAdapter)"| zenohd
```

ワイヤ型の SSoT は `protocol/proto/*.proto`（詳細は [07_protocol.md](07_protocol.md)）。

---

## 親 client ↔ 子 host-server

```mermaid
flowchart LR
    app["client/app<br/>host_supervisor"]
    host["client/host-server"]
    protoIpc["protocol<br/>host_ipc フレーミング"]

    app -->|"オンデマンド spawn<br/>ready 行の ipc="| host
    app <-->|"loopback IPC<br/>SHUTDOWN / control"| host
    protoIpc -.-> app & host
```

Job Object（Win）/ 親死亡シグナル（Linux）でクラッシュ道連れは `host_supervisor` 側の責務。
