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
    client -->|"③ HTTPS rooms / tokens / scene / place_read<br/>moderation/voice_reports（音声通報）"| world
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
    client <-->|"⑭ Zenoh Session<br/>(zenoh-connect)<br/>音声は …/audio/{sender_sub}（host を経由しない）"| zenohd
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

## 音声パス（x0149〜x0154）

音声は **空間ホストを通らない**。端末が Relay（zenohd・純中継）経由で `…/audio/{sender_sub}` に Opus フレームを流す。ワイヤ契約は `protocol/proto/audio.proto` と `protocol/src/audio_wire.rs`。

```mermaid
flowchart TB
    classDef elx fill:#4e2a8e,stroke:#d0bfff,color:#fff
    classDef rust fill:#b7410e,stroke:#ffd8a8,color:#fff
    classDef cfg fill:#374151,stroke:#9ca3af,color:#fff
    classDef store fill:#1b4332,stroke:#74c69d,color:#fff

    subgraph sender["送信端末 client/app"]
        mic["audio-io<br/>mic → Opus"]:::rust
        tx["voice-bus 送信<br/>Ed25519 署名 → Room-key AEAD"]:::rust
    end

    zenohd["relay-server (zenohd)<br/>ACL audio-peer（CN 単位）"]:::cfg

    subgraph receiver["受信端末 client/app"]
        rx["voice-bus 受信ゲート<br/>Fast Discard → AEAD → 署名 → replay"]:::rust
        jit["audio-core<br/>jitter · shield · mixer · limiter"]:::rust
        spk["audio-io<br/>スピーカー"]:::rust
        ring["voice-clip<br/>RAM 60 秒リング"]:::rust
        flow["app/voice_report*.rs<br/>ReportFlow（2 段階確認）+ HTTP"]:::rust
    end

    subgraph worldSide["world-server"]
        tokenIssue["POST …/tokens<br/>tos_version / age_tier / content_rating 門番<br/>allow_p2p=false"]:::elx
        audit["Audit.ConnectionAuditLog<br/>発行メタデータのみ"]:::elx
        report["POST /api/v1/moderation/voice_reports"]:::elx
        port["Moderation.VoiceReportPort<br/>voice-report-intake (Port)"]:::elx
        clip["Moderation.ClipStore<br/>私有ストア（Local / R2）"]:::store
    end

    mic --> tx -->|"put"| zenohd -->|"sub"| rx
    rx --> jit --> spk
    rx --> ring
    tx -.->|"自分の送信フレーム<br/>（本人音声を添付する場合）"| ring
    tokenIssue --> audit
    ring --> flow
    flow -->|"明示確定後のみ<br/>VoiceReportClip"| report
    report --> port
    report -->|"発行台帳と照合"| audit
    report --> clip
```

| 経路 | 方向 | 内容 | 出典 |
|:---|:---|:---|:---|
| 音声ストリーム | client ↔ zenohd ↔ client | `…/audio/{sender_sub}`（Room 鍵 AEAD・送信者の Ed25519 署名）。`session_pub` は Presence から得る | `voice-bus` · `audio_wire.rs` |
| 通報アップロード | client → world（HTTPS） | `VoiceReportClip`（音声なし通報は空本文）。Bearer は auth JWT | `app/src/voice_report_api.rs` · `voice_report_controller.ex` |
| 通報の検証 | world 内（Port + OTP） | Port が境界検査と digest を作り、OTP が `ConnectionAuditLog` との帰属照合と `:crypto` Ed25519 検証を行う | `voice_report_intake` · `voice_report_verifier.ex` |
| 通報の保管 | world → 私有ストア | 検証後に `voice_reports/<uuid>.bin` として保管。公開 CAS（assets-server）とは別系統で、HTTP の読出口は無い | `clip_store.ex` |
| 接続メタデータ | world 内 | Room Token 発行ごとに、帰属項目と詳細項目（IP・port・証明書指紋・レーティング）を監査ログへ保存する。通常の参照と通報の検証は帰属項目だけを読む。音声・チャット本文は載らない | `audit/connection_audit_log.ex` |

**保証（この図）**: 実装済みの音声送受信・通報・保管の経路と、host を経由しない点。  
**非保証**: 実際の遅延・損失・混雑下の挙動（負荷・遅延計測は x0154 Phase 2c）、ダイレクト P2P（`allow_p2p` は常に false）、Relay の Zenoh ACL による送信者なりすましの防止（ACL は CN 単位。署名検証が認証の根拠）。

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
