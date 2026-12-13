# L3 — `relay-server/` + `relay-agent/` + `wt-gateway/`

[← protocol](07_protocol.md) · [次: client workspace →](09_client_workspace.md)

---

## 役割分担

```mermaid
flowchart TB
    classDef cfg fill:#374151,stroke:#9ca3af,color:#fff
    classDef rust fill:#005f73,stroke:#94d2bd,color:#fff

    relayServer["relay-server/<br/>config*.json5<br/>zenohd プロセス用設定"]:::cfg
    relayAgent["relay-agent/<br/>Rust HTTP allocate"]:::rust
    wtGw["wt-gateway/<br/>WT 1-RTT auth skeleton"]:::rust

    world["world-server<br/>Allocation / WT ticket"]
    clients["client/app · host-server<br/>zenoh-connect"]
    browser["Browser Guest (Web)"]
    zenohd["zenohd バイナリ<br/>(外部)"]

    relayServer --> zenohd
    world -->|"JWT aud=alchemy-relay"| clients
    clients -->|"POST /v1/allocate + CSR"| relayAgent
    relayAgent -->|"JWKS 検証"| world
    relayAgent -->|"短命 mTLS 証明書"| clients
    clients -->|"TLS+mTLS で接続"| zenohd

    world -->|"WT ticket + wt_endpoint"| browser
    browser -->|"WT control Stream ticket"| wtGw
    wtGw -->|"verify claims / JWKS"| world
    wtGw -->|"POST /v1/wt/allocate<br/>CSR + WT ticket (x0157)"| relayAgent
```

`relay-server/` にアプリソースはほぼ無く、**zenohd の JSON5**（`config.json5` / `config.wan.json5` 等）と scripts。  
`relay-agent/` が Alchemy 側の allocate ゲート（ネイティブ Allocation + Web 案 A′）。  
`wt-gateway/` は Web Guest の **1-RTT 認証骨格**（x0156）。Zenoh 中継は [x0158](../../roadmap/slices/x0158-wt-gateway-zenoh-echo.md)。

---

## `relay-agent/` 内部

```
relay-agent/
└── src/
    ├── lib.rs          # Allocation allocate / JWKS / CSR 署名
    ├── wt_allocate.rs  # x0157 POST /v1/wt/allocate（案 A′）
    ├── main.rs
    ├── metrics.rs
    └── throughput.rs
```

```mermaid
flowchart LR
    http["HTTP listener"]
    alloc["POST /v1/allocate<br/>Allocation Token"]
    wt["POST /v1/wt/allocate<br/>WT ticket + CSR"]
    jwt["world JWKS verify"]
    claims["protocol wt_ticket claims"]
    thr["throughput<br/>sub×IP バケット"]
    csr["OpenSSL CSR 署名"]
    met["metrics"]

    http --> alloc --> jwt --> thr --> csr
    http --> wt --> jwt --> claims --> thr --> csr
    http --> met
```

**音声（x014d）**: `relay-server/config.wan*.json5` の `audio-peer` ACL が `…/audio/{sender_sub}` 族（`…/audio/*`）の put / subscribe だけを host・guest 双方に許す（純中継・Storage なし）。ACL は証明書 CN 単位で、キー式の `{sender_sub}` 区間は偽装できる。送信者の真正性は ACL ではなく Ed25519 署名で決まる（[02_runtime_flows.md](02_runtime_flows.md#音声パスx0149x0154)）。

**保証**: Token / WT ticket 検証後にクライアント CSR へ短命証明書を返す（秘密鍵は返さない）。Web 経路は無 ticket CSR を署名しない；claim 正本は `protocol/testdata/wt_ticket/`（コピー禁止）。  
**非保証**: CCU/QoS、L7 Zenoh プロキシ、マルチリレー発見、Kick/revoke。

---

## `wt-gateway/` 内部（x0156）

```
wt-gateway/
├── src/
│   ├── lib.rs
│   ├── auth.rs      # 1-RTT 状態機械・pre-auth discard
│   ├── session.rs   # T1 (sub, room_id) ≤ 2
│   ├── ticket.rs    # claim / JWKS 検証
│   ├── allocate.rs  # allocate ゲート（認証後のみ）
│   ├── origin.rs
│   └── metrics.rs
└── tests/auth_skeleton.rs
```

**保証**: 制御 Stream の ticket フレーム（[`wt_control`](07_protocol.md)）検証成功と T1 登録まで allocate を呼ばない；偽 aud / 欠落 / 期限切れは protocol 共有ベクタで否定（`vector-harness` の claim 注入はテスト専用；本番経路は Stream→JWT）；認証前 Datagram / 他 Stream は **破棄のみ**（close しない）；P2 `allowed_prefix`；Origin 許可リスト；Cookie WT 認証なし。  
**非保証**: ライブ `wtransport` 待受、zenohd 結線（x0158）、Gateway→agent の本番 HTTP 結線、ブラウザ E2E。
