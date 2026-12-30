# L3 — `client/` Cargo workspace

[← relay](08_relay.md) · [次: client/app →](10_client_app.md)

```
client/
├── Cargo.toml          # workspace 定義
├── app/                # 親プロセス VRAlchemy (crate name: client)
├── client-core/        # 共有編集・マテリアル等（S27）
├── host-server/        # 子プロセス空間ホスト
├── shared-sim/         # 両者共有シミュレーション
├── zenoh-connect/      # Zenoh セッション open 共通
├── trust/              # Manifest/Presence 信頼ゲート
├── ui-core/ · ui-text/ # Dash 用 UI 基盤
├── vcs-store/          # ローカル Spatial VCS（app 結線済み・s-1105）
├── audio-core/         # 音声 DSP 安全コア（純ロジック）
├── audio-io/           # デバイス I/O（cpal）+ Opus 境界
├── voice-clip/         # 通報用 RAM 60 秒リング + 下書き
├── voice-bus/          # Zenoh 音声バス（受信ゲート・送信・ミックス）
├── e2e-probe/          # 試験用
├── voice-e2e-probe/    # 音声 WAN E2E 試験用
├── pool/               # 世代付きプール／ロックフリー読み取りスラブ（s-1092；s-1093 で `app` Dual-AST CPU スロットへ結線；s-1094 で `shared_state` が高頻度ポーズ／override を `ConcurrentSlab` 消費）
├── web-guest/          # Web Guest（S0 入室シェル・wasm・static）
└── fixtures/
```

---

## クレート依存グラフ

```mermaid
flowchart TB
    classDef bin fill:#b7410e,stroke:#ffd8a8,color:#fff
    classDef lib fill:#9b2226,stroke:#f4a261,color:#fff
    classDef proto fill:#005f73,stroke:#94d2bd,color:#fff

    protocol["../protocol<br/>alchemy-protocol"]:::proto

    app["app (client)"]:::bin
    host["host-server"]:::bin
    probe["e2e-probe"]:::bin

    sim["shared-sim"]:::lib
    core["client-core"]:::lib
    zc["zenoh-connect"]:::lib
    trust["trust"]:::lib
    uiCore["ui-core"]:::lib
    uiText["ui-text"]:::lib
    vcs["vcs-store"]:::lib
    audCore["audio-core"]:::lib
    audIo["audio-io"]:::lib
    vClip["voice-clip"]:::lib
    vBus["voice-bus"]:::lib
    vProbe["voice-e2e-probe"]:::bin
    pool["pool (alchemy-pool)"]:::lib
    webGuest["web-guest"]:::lib

    protocol --> app & host & sim & core & zc & trust & vcs & probe & audIo & vClip & vBus & vProbe & webGuest
    core --> webGuest
    sim --> app & host & core
    core --> app
    zc --> app & host & trust & probe
    trust --> app
    vcs --> app
    uiCore --> app & uiText
    uiText --> app
    audCore --> audIo & vBus & app
    audIo --> vBus & app
    vClip --> vBus & app
    vBus --> app & vProbe
    audIo & vClip --> vProbe
    zc --> vProbe
    pool --> app
```

音声帯は `host-server` にリンクしない（音声は端末同士が Relay 経由で送受信し、空間ホストは通らない）。`pool`（`alchemy-pool`）は **s-1093** で `app` の `MaterialTableCpu` Dual-AST CPU スロットへ結線済み。**s-1094** で `app` の `shared_state` が高頻度ポーズ／ホルダー／volatile override を `ConcurrentSlab`、低頻度一括スナップショット（`box_defs`・`pending_world_mesh`）を `arc-swap` で読む。`client-core` / `web-guest` からは依存しない。

---

## 実行時プロセス境界

```mermaid
flowchart LR
    app["app/<br/>描画 · UI · OSC · HTTPS"]
    host["host-server/<br/>物理 · Zenoh publish"]
    sim["shared-sim/<br/>(両バイナリに静的リンク)"]

    app -->|"HostSupervisor spawn<br/>+ loopback IPC"| host
    app -.-> sim
    host -.-> sim
```

`shared-sim` は別プロセスではなく、**両バイナリが同じクレートをリンク**する共有ロジック。

---

## 各クレートのフォルダ責務（一覧）

| パス | 保証の単位 |
|:---|:---|
| `app/` | 窓/XR・Dash・バス購読・HostSupervisor・assets/auth HTTP |
| `host-server/` | Room Token 検証・sim tick・Zenoh 配信・制御プレーン |
| `client-core/` | 編集・マテリアル・Gizmo・Clock / `SpaceTransport` trait。**x0159** `wt_space`: protocol D11 carriage 実行・`protocols`・Datagram 黙殺検出（実 WT ソケットは非保証）。**s-1149 / s-1156** `avatar_import/`: `#![forbid(unsafe_code)]`・WASM 互換・ゼロ外部 JSON 依存の 55 種 Humanoid 骨格（`HumanoidBone`）・VRM 1.0（`VRMC_vrm` / `VRMC_springBone`）・VRM 0.x（`VRM`）・`ALCHEMY_avatar` v1（`alchemy_ext/`：`schema_version == 1` 厳格検証・`eye_height_m`・`s-1053` 互換 `liltoon_materials`・VRC PhysBone 由来 `secondary_chains`・Modular Avatar `expressions` トグル・`tools/unity-alchemy-exporter/TestVectors/ma_sample_avatar_v1.json` 単一テストベクタ同期）・厳格汎用 glTF ボーン名ヒューリスティックの純粋パーサ、SpringBone → `AvatarRigBuffer` 変換（上限超過は診断付き fail-closed 切り捨て）、およびアバター構成自動判定（`classify_avatar_structure`） |
| `web-guest/` | S0 入室シェル（login→`/tokens`→RAM `session_sk`→WT lease、refresh 永続化なし）、二重タブ lock、公開入口診断、opaque デモ。**s-692**: `wasm` は AES-GCM / ワイヤ / Manifest gate / Host 署名済みポーズの検証、`static/public/room-guest.mjs` は WebCrypto（World JWT 検証・Intent 署名）・WT・見下ろし描画。**s-899**: `open_frame_json` / `verified_frame_tick`（`AeadKind::Frame`）が FlatBuffers `FrameDelta` 外側署名＋Verifier を検証・適用し、`open_snapshot_json`（`AeadKind::Snapshot`）は Protobuf `RenderFrame` を維持。Windows ローカルで `wasm-bindgen` の JS/Wasm を生成し、実 Host の Room Frame を読める。Wasm の公開配布・デモ bin lease ACK・ネイティブ同等描画は非保証 |
| `shared-sim/` | Scene Store / SimArena / Dual-AST / Shader AST / AVBD 剛体・BVH2（s-1091・s-1121）/ Humanoid 55 ボーン IK（`avatar_ik`・s-1151）/ 二次ボーン XPBD（`avatar_rig`）周辺の純ロジック。**s-1096:** 未使用 `wide` を引退し、AABB merge を `fearless_simd` で SIMD 化（overlap は単発がスカラーの方が速いのでスカラー維持。`forbid(unsafe_code)`・wasm32 スカラー fallback。AVBD 並進は AoS gather がスカラーより遅かったためスカラー維持） |
| `zenoh-connect/` | connect 文字列・TLS/mTLS・allocate ヘルパ |
| `trust/` | seal/attest ゲート（Discard のみ、Leave しない） |
| `ui-core/` | Dash 非依存の決定的 UI view |
| `ui-text/` | フォント atlas / shaper（`ui-core` 上） |
| `vcs-store/` | ローカル VCS + assets promote/negotiate/push クライアント（`redirects(0)`・timeout・`repo_id` 検証；`app` 結線済み・s-1105）。**s-1204:** CAS は 64 桁 16 進パス・原子的書き込み。push は negotiate 未要求ハッシュ拒否とアップロード前の内容ハッシュ再照合 |
| `audio-core/` | 音声 DSP の安全側（ハードリミッタ・ジッタバッファ・VAD/DTX・距離減衰・パーソナルスペース・ミキサー・**s-1152** `AudioLevelSnapshot` リップシンク向けゼロアロケーション RMS/帯域計測）。`forbid(unsafe_code)`・ホットパスは割り当てなし。**s-1096:** 既定は外部依存なし。optional feature `simd` のときだけ `fearless_simd` でミックス／リミッタを SIMD 化（`voice-bus` / `app` / `audio-io` が `simd` を有効化）。距離バッチ本番はスカラー（AoS gather SIMD が遅かった）。wasm32 は simd128 なしでスカラー fallback |
| `audio-io/` | OS デバイス（`cpal`）と Opus（`opus`）をフレーム境界（48 kHz・20 ms）に閉じる。デバイス変更で送信を止める transmit gate、ヘッドレス用 `NullAudioBackend` |
| `voice-clip/` | 通報用の RAM 専用リング（直近 60 秒）と明示下書き（最大 5 分）。ディスク・ネットワーク I/O を持たない |
| `voice-bus/` | Zenoh 音声バス: 受信ゲート（Fast Discard → AEAD → Ed25519 → replay → ミュート再照合）・送信（符号化 → 署名 → 封緘）・音声スレッド・ミュート/ブロック方針。GUI・部屋・HTTP を知らず、鍵・Presence・署名は組み込み側（`app` の `bus/audio_env.rs`、`voice-e2e-probe`）が `VoiceEnv` で渡す |
| `voice-e2e-probe/` | Compose の WAN 音声 E2E（なりすまし・改ざん・ミュートすり抜けの否定系を含む）。`voice-bus` を `test-support` で呼び、本番と同じゲートを通す。**s-1114:** `VOICE_E2E_MODE=load`（Phase 2c）で Release 計測・決定論的パケットロス／ジッタ注入・30Hz Frame トラフィック併走・構造化 JSON/CSV メトリクス出力ハーネスを提供 |
| `e2e-probe/` | ワイヤ結合試験 |
| `pool/` | **s-1092:** ゼロ外部依存の内部クレート `alchemy-pool`。`CachePadded`（128B）・`SlotPool`（24-bit 世代・FIFO 再利用）・`ConcurrentSlab`＋エポック解放の安全ファサード。`unsafe` はこのクレート内に閉じ、公開 API は安全。`client-core` / `web-guest` からは独立。**s-1093:** `app` の `MaterialTableCpu` が Dual-AST `SlotPool` を消費。**s-1094:** `app` の `shared_state` が `ConcurrentSlab` を消費 |

通報フロー（`ReportFlow`）と HTTP は音声クレートではなく `app/src/voice/report/`・`report_api.rs` にある。`app` の音声結線は `bus/audio*.rs`・`voice/control.rs`（Voice パネルは `system_ui/dash/room/`・`system_ui/voice_ui/`、通報ダイアログは `system_ui/dash/report/`・`report_ui.rs`・`click/voice_report.rs`、シールド用のフレンド取得は `friend_refresh.rs`、ローカル永続ブロックは `voice/block_prefs.rs`）。

深掘り: [10_client_app.md](10_client_app.md) · [11_host_server.md](11_host_server.md) · [12_shared_sim.md](12_shared_sim.md)
