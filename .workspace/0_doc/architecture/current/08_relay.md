# L3 — `relay-server/` + `relay-agent/`

[← protocol](07_protocol.md) · [次: client workspace →](09_client_workspace.md)

---

## 二箱の役割分担

```mermaid
flowchart TB
    classDef cfg fill:#374151,stroke:#9ca3af,color:#fff
    classDef rust fill:#005f73,stroke:#94d2bd,color:#fff

    relayServer["relay-server/<br/>config*.json5<br/>zenohd プロセス用設定"]:::cfg
    relayAgent["relay-agent/<br/>Rust HTTP allocate"]:::rust

    world["world-server<br/>Allocation Token 発行"]
    clients["client/app · host-server<br/>zenoh-connect"]
    zenohd["zenohd バイナリ<br/>(外部)"]

    relayServer --> zenohd
    world -->|"JWT aud=alchemy-relay"| clients
    clients -->|"POST /v1/allocate + CSR"| relayAgent
    relayAgent -->|"JWKS 検証"| world
    relayAgent -->|"短命 mTLS 証明書"| clients
    clients -->|"TLS+mTLS で接続"| zenohd
```

`relay-server/` にアプリソースはほぼ無く、**zenohd の JSON5**（`config.json5` / `config.wan.json5` 等）と scripts。  
`relay-agent/` が Alchemy 側の allocate ゲート。

---

## `relay-agent/` 内部

```
relay-agent/
└── src/
    ├── lib.rs      # allocate / JWKS / CSR 署名
    ├── main.rs
    ├── metrics.rs
    └── throughput.rs
```

```mermaid
flowchart LR
    http["HTTP listener<br/>POST /v1/allocate"]
    jwt["Allocation Token<br/>verify (world JWKS)"]
    thr["throughput<br/>sub×IP バケット"]
    csr["OpenSSL CSR 署名<br/>CN=alchemy-host|guest"]
    met["metrics"]

    http --> jwt --> thr --> csr
    http --> met
```

**音声（x014d）**: `relay-server/config.wan*.json5` の `audio-peer` ACL が `…/audio/{sender_sub}` 族（`…/audio/*`）の put / subscribe だけを host・guest 双方に許す（純中継・Storage なし）。ACL は証明書 CN 単位で、キー式の `{sender_sub}` 区間は偽装できる。送信者の真正性は ACL ではなく Ed25519 署名で決まる（[02_runtime_flows.md](02_runtime_flows.md#音声パスx0149x0154)）。

**保証**: Token 検証後にクライアント CSR へ短命証明書を返す（秘密鍵は返さない）。  
**非保証**: CCU/QoS、L7 Zenoh プロキシ、マルチリレー発見。
