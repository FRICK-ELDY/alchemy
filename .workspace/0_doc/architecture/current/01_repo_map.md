# L1 — トップレベルフォルダ地図

[← README](README.md) · [次: 実行時フロー →](02_runtime_flows.md)

コード上の **パス依存**（`mix` path / Cargo `path`）を中心に置く。

---

## フォルダ役割

| パス | 中身 | ライセンス層 |
|:---|:---|:---|
| `protocol/` | Protobuf（音声ワイヤ `audio.proto` を含む）+ Rust クレート `alchemy-protocol` + Port 用 bin | Apache-2.0 |
| `relay-server/` | zenohd 用 JSON5 設定（アプリコードほぼ無し） | Apache-2.0 |
| `relay-agent/` | Allocation Token 検証 → 短命 mTLS 署名 HTTP | Apache-2.0 |
| `auth-server/` | Phoenix/Ash 認証・社交・JWKS | MPL-2.0 |
| `assets-server/` | Phoenix CAS / Drive / VCS / SpawnTicket | MPL-2.0 |
| `world-server/` | Phoenix/Ash 部屋・Room Token・Verifier フック・Zenoh・音声通報の受付/検疫保管・接続メタデータ監査 | MPL-2.0 |
| `shared/` | Elixir 共通 3 パッケージ | MPL-2.0 |
| `client/` | Cargo workspace（親 client / 子 host-server / 音声帯 `audio-*` `voice-*` 等） | MPL-2.0 |
| `edge/` | cloudflared 設定例のみ | — |

---

## ビルド時依存（フォルダ → フォルダ）

```mermaid
flowchart LR
    classDef elx fill:#4e2a8e,stroke:#d0bfff,color:#fff
    classDef rust fill:#b7410e,stroke:#ffd8a8,color:#fff
    classDef wire fill:#005f73,stroke:#94d2bd,color:#fff
    classDef shared fill:#3c096c,stroke:#e0aaff,color:#fff

    proto["protocol/"]:::wire
    relayAg["relay-agent/"]:::wire

    auth["auth-server/"]:::elx
    assets["assets-server/"]:::elx
    world["world-server/"]:::elx

    ac["shared/alchemy_auth_client"]:::shared
    cip["shared/alchemy_client_ip"]:::shared
    rl["shared/alchemy_rate_limit"]:::shared

    client["client/ (workspace)"]:::rust
    app["client/app"]:::rust
    host["client/host-server"]:::rust
    sim["client/shared-sim"]:::rust
    zc["client/zenoh-connect"]:::rust
    trust["client/trust"]:::rust
    uiCore["client/ui-core"]:::rust
    uiText["client/ui-text"]:::rust
    vcs["client/vcs-store"]:::rust
    probe["client/e2e-probe"]:::rust
    audCore["client/audio-core"]:::rust
    audIo["client/audio-io"]:::rust
    vClip["client/voice-clip"]:::rust
    vBus["client/voice-bus"]:::rust
    vProbe["client/voice-e2e-probe"]:::rust

    cip --> auth & assets & world
    rl --> auth & assets & world
    ac --> assets & world

    proto --> app & host & sim & zc & trust & vcs & probe & audIo & vClip & vBus & vProbe
    sim --> app & host
    zc --> app & host & trust & probe
    trust --> app
    uiCore --> app & uiText
    uiText --> app
    audCore --> audIo & vBus
    audIo --> vBus
    vClip --> vBus
    vBus --> app & vProbe
    audIo & vClip --> vProbe
    audCore & audIo & vClip --> app
    zc --> vProbe

    world -.->|"実行時 JWKS / JWT 契約"| relayAg
```

### `shared/` の取り込み先

| パッケージ | auth | assets | world |
|:---|:---:|:---:|:---:|
| `alchemy_client_ip` | ✓ | ✓ | ✓ |
| `alchemy_rate_limit` | ✓ | ✓ | ✓ |
| `alchemy_auth_client` | — | ✓ | ✓ |

auth は JWKS **発行側**のため `alchemy_auth_client` を依存しない。

### `client/` workspace members → `protocol`

| クレート | `alchemy-protocol` | その他 workspace 依存 |
|:---|:---:|:---|
| `app` (`client`) | ✓ | shared-sim, zenoh-connect, trust, ui-core, ui-text, audio-core, audio-io, voice-bus, voice-clip |
| `host-server` | ✓ | shared-sim, zenoh-connect |
| `shared-sim` | ✓ | — |
| `zenoh-connect` | ✓ | — |
| `trust` | ✓ | zenoh-connect |
| `vcs-store` | ✓ | —（現状 `app` からは未リンク） |
| `ui-core` | — | — |
| `ui-text` | — | ui-core |
| `e2e-probe` | ✓ | zenoh-connect |
| `audio-core` | — | —（DSP の純ロジック。外部依存なし） |
| `audio-io` | ✓ | audio-core（+ 外部 `cpal` / `opus`） |
| `voice-clip` | ✓ | — |
| `voice-bus` | ✓ | audio-core, audio-io, voice-clip（+ `zenoh`） |
| `voice-e2e-probe` | ✓ | audio-io, voice-bus（`test-support`）, voice-clip, zenoh-connect |

音声帯（x0149〜x0154）は **`app` と `voice-e2e-probe` だけがリンク**する。`host-server` は音声を扱わない（音声は `…/audio/{sender_sub}` を Relay 経由で端末同士が送受信し、空間ホストは通らない。`allow_p2p` は常に false）。

---

## Port 境界（Elixir ↔ `protocol` bins）

```mermaid
flowchart TB
    assets["assets-server/<br/>Blake3.Worker · VcsObject.Worker"]
    world["world-server/<br/>ManifestSealHash.Worker · Moderation.VoiceReportPort"]
    bins["protocol/src/bin/<br/>blake3-hash · vcs-object · manifest-seal-hash · voice-report-intake"]

    assets -->|"{:packet,4} Port<br/>blake3-hash · vcs-object"| bins
    world -->|"{:packet,4} Port<br/>manifest-seal-hash · voice-report-intake"| bins
```

Rust のワイヤクレート本体は Elixir にリンクせず、**外部バイナリ Port** でハッシュ／VCS オブジェクト検証・Manifest seal ハッシュ・通報クリップの境界検査（world のみ）を共有する。
