# L2 — 実行時の繋がり（フォルダ間）

[← リポジトリ地図](01_repo_map.md) · [次: shared →](03_shared.md)

ビルド依存ではなく、**どのプロセス同士が、どの経路で話すか**を俯瞰する。個々の HTTP ルート、Zenoh キー族、IPC メッセージの詳細は、サービス別・経路別の文書を参照。

---

## 全体（HTTPS + Zenoh + IPC）

```mermaid
flowchart TB
    classDef elx fill:#4e2a8e,stroke:#d0bfff,color:#fff
    classDef rust fill:#b7410e,stroke:#ffd8a8,color:#fff
    classDef cfg fill:#374151,stroke:#596477,color:#fff
    classDef wire fill:#005f73,stroke:#94d2bd,color:#fff

    client["client/app<br/>(親プロセス)"]:::rust
    host["client/host-server<br/>(子プロセス)"]:::rust
    auth["auth-server"]:::elx
    assets["assets-server"]:::elx
    world["world-server"]:::elx
    worldExt["相手運営 world-server B<br/>(任意・案内の連合 s-1115)"]:::elx
    assetsExt["外部承認済み assets-server<br/>(任意・alch:// s-1116)"]:::elx
    zenohd["relay-server<br/>(zenohd)"]:::cfg
    agent["relay-agent"]:::wire

    client -->|"① HTTPS 認証・社交 API"| auth
    client -->|"② HTTPS アセット API"| assets
    client -.->|"②′ HTTPS 外部 alch:// 取得<br/>(許可台帳一致・Bearer 非送出 s-1116)"| assetsExt
    client -->|"③ HTTPS ルーム・モデレーション・連合 API"| world
    host -->|"④ HTTPS Room Token・ホスト API"| world
    host -->|"⑤ JWKS 取得"| world
    host -->|"⑥ SpawnTicket / Place 関連で JWKS"| assets

    auth -->|"⑦ S2S 社交関係の変更通知"| world
    world -->|"⑧ S2S アクセス照会"| auth
    world -->|"⑨ JWKS fetch"| auth
    world -->|"⑩ JWKS fetch (SpawnTicket)"| assets
    assets -->|"⑪ JWKS fetch"| auth
    assets -->|"⑫ JWKS fetch (PlaceRead 等)"| world
    world -.->|"⑫′ S2S 展示カタログ定期取得<br/>(FederationS2S s-1115)"| worldExt
    assetsExt -.->|"⑫″ 連合 JWKS / place_hashes<br/>(BoundedGet s-1116)"| world

    client -->|"⑬ spawn / pipe IPC"| host
    client <-->|"⑭ Zenoh Session<br/>(zenoh-connect)"| zenohd
    host <-->|"⑮ Zenoh Publish/Sub"| zenohd
    world <-->|"⑯ zenohex アダプタ"| zenohd
    client & host -.->|"⑰ RELAY_ALLOCATE_URL<br/>短命 mTLS"| agent
    agent -->|"⑱ JWKS / Allocation Token 検証"| world
    world -.->|"⑲ /health 死活・過負荷監視 (s-1118)"| agent
```

`assets-server` と `world-server` は、Elixir から [protocol の外部バイナリ](07_protocol.md)も Port で呼ぶ。各 HTTP ルートや Port の利用箇所は [auth](04_auth_server.md)・[assets](05_assets_server.md)・[world](06_world_server.md)・[relay](08_relay.md) の文書を参照。

外向け HTTPS 入口の例は [Cloudflare Tunnel](../../../../edge/cloudflared/README.md)（auth・world・assets 向け）。デプロイ構成の全体はこの地図の対象外。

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

## Windows ローカルの実 Host ↔ Web Guest（s-692）

Client は既存の HostSupervisor で Windows 上の `host-server` を起動する。専用起動では Client の設定ディレクトリと OS 資格情報ストアのサービス名を日常用から分離する。Client と Host は専用 Compose の World/Auth 等の HTTP API と Zenoh mTLS に接続する。ブラウザは World の同一 Origin でシェル・開発用ログイン・Guest `/tokens`・JWKS を使い、発行された WT endpoint に接続する。

Gateway は ticket を検証し、Relay Agent 発行の guest mTLS で同じ Zenoh に入る。ブラウザの Manifest/Snapshot query と入力は実 Host に届く。戻る Snapshot/Frame をブラウザが検証し、Host が返した入力 sequence の ACK とポーズを描画に使う。処理の権威は Host のまま。詳細は [relay](08_relay.md) と [信頼境界](../trust-boundary.md#web-guest--webtransport-gateway設計方針)。

---

## 音声パス（x0149〜x0154）

クライアント間の音声は Relay 経由、通報はクライアントから world への HTTPS。[音声通話・当事者通報の実行時経路](flows/voice-safety.md)に詳細を置く。

---

## 親 client ↔ 子 host-server

```mermaid
flowchart LR
    app["client/app<br/>host_supervisor"]
    host["client/host-server"]
    protoIpc["protocol<br/>host_ipc フレーミング"]

    app -->|"オンデマンド spawn<br/>pipe READY"| host
    app <-->|"親子 pipe IPC<br/>SHUTDOWN / AUTH_PUSH / KICK_EVICT"| host
    protoIpc -.-> app & host
```

Job Object（Win）/ 親死亡シグナル（Linux）でクラッシュ道連れは `host_supervisor` 側の責務。

---

## 任意起動 `ai-server` / `ai-inference`（Optional Profile・s-999 / s-998 / s-1000 / s-1001 / s-1002）

```mermaid
flowchart LR
    caller["検証用クライアント (ai-experimental)<br/>または検証用呼び出し元"]
    ai["ai-server<br/>(Elixir/OTP・任意起動)"]
    inf["ai-inference<br/>(Rust Linux x86_64・独立プロセス)"]
    model["承認済み GGUF モデル<br/>(ローカル読取専用)"]
    host["host-server<br/>(通常 EditProposal 経路)"]

    caller <-->|"親子専用 stdin / stdout<br/>4B 長さ付き UTF-8 JSON (≤16 KiB)<br/>explain / propose_box_row / cancel"| ai
    ai <-->|"Elixir Port (stdin / stdout)<br/>4B 長さ付き UTF-8 JSON (≤16 KiB)"| inf
    inf -->|"SHA-256 照合 + Landlock 読取限定"| model
    caller -.->|"明示承認後のみ通常署名<br/>EditSpawnPrefab (提案→確定分離)"| host
```

- 標準構成（`client`［`default = []`］/ `host-server` / `auth-server` / `world-server` / `assets-server` / `relay-server`）は `ai-server` および `ai-inference` を起動・接続・参照せず、専用 UI・子プロセス管理コードを含まない。
- 検証用配布（`client --features ai-experimental`・s-998 / s-1001 / s-1002）でも既定オフとし、起動直後・錬成の庭・未入室・本人同意前は起動・送信ゼロ。三者許可・専用試験ルーム・自作試験箱由来・送信前確認スナップショットを通過したときのみ配布設定固定の同一端末 `ai-server`（Mock または `--backend rust_port` 実モデル）を親子専用 stdio で起動する。**説明（`explain`）**は候補 ID と手元の観察結果を照合して不明 ID・矛盾候補・自由文／操作命令を拒否し、ローカル観察事実とモデル選択説明を分離した読み取り専用表示のみを行う。**配置案（`propose_box_row`・s-1002）**は本人が手元指定した基準点（非送信）に対し確認済み定型依頼のみを送り、返却された定型仕様（`box`/`red`/`3`/有限間隔 `0.60..=2.50 m`）から Client が計算した同一 `ValidatedBoxRowPlan` をローカル専用 3D プレビュー（共有シーン・当たり判定・Undo・Save 不変）と本人明示承認後の通常署名 `EditSpawnPrefab`（`host-server` `apply_spawn_prefab` で受理・`EditCommit` 確定）で共用する。提案と確定は厳格に分離され、再生成・基準点／世代／権限変更で古い案を無効化、二重クリックで重複発行せず、応答不明時は自動再送せず同期後に案内する。オフ／退出／切替／終了時に `cancel` 送信＋バックグラウンド回収を行う。
- `ai-server` は公開ポート・分散 Erlang・外部ネットワーク・DB を開かず、親子専用の標準入出力のみを使う（診断ログは stderr 固定）。既定バックエンドは `AiServer.Backend.Mock`、`--backend rust_port` 明示指定時のみ独立した `ai-inference` バイナリを Elixir Port 経由で起動する（自動探索・Mock への自動フォールバック禁止、親の環境変数非引き渡し）。
- `ai-inference` は `Linux x86_64` 先行の Pure Rust CPU バイナリ（`candle-core` + `candle-transformers` 0.11.1 CPU 専用・Python/C/C++ 依存なし）。モデル読込前に `setrlimit`・`PR_SET_NO_NEW_PRIVS`・Landlock（許可モデルファイル 1 件のみ読取）・seccomp-bpf（ネットワーク・`execve`・`fork` 等を `EPERM` 拒否）を適用し、承認済み GGUF（SHA-256・サイズ上限・メタデータ検査）で固定候補識別子のみを返す。Windows/macOS・GPU・自由対話品質・ワールド接続・編集権限は非保証。
