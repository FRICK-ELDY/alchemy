# 音声通話・当事者通報の実行時経路

[← 実行時フロー](../02_runtime_flows.md) · [ワイヤ契約](../07_protocol.md) · [信頼境界](../../trust-boundary.md)

音声は **空間ホストを通らない**。端末が Relay（zenohd・純中継）経由で `…/audio/{sender_sub}` に Opus フレームを流す。ワイヤ契約は `protocol/proto/audio.proto` と `protocol/src/audio_wire/`。

```mermaid
flowchart TB
    classDef elx fill:#4e2a8e,stroke:#d0bfff,color:#fff
    classDef rust fill:#b7410e,stroke:#ffd8a8,color:#fff
    classDef cfg fill:#374151,stroke:#596477,color:#fff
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
        flow["app/voice/report/ · report_api.rs<br/>ReportFlow（2 段階確認）+ HTTP"]:::rust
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
| 音声ストリーム | client ↔ zenohd ↔ client | `…/audio/{sender_sub}`（Room 鍵 AEAD・送信者の Ed25519 署名）。`session_pub` は Presence から得る | `voice-bus` · `audio_wire/` |
| 通報アップロード | client → world（HTTPS） | `VoiceReportClip`（音声なし通報は空本文）。Bearer は auth JWT | `app/src/voice/report_api.rs` · `voice_report_controller.ex` |
| 通報の検証 | world 内（Port + OTP） | Port が境界検査と digest を作り、OTP が `ConnectionAuditLog` との帰属照合と `:crypto` Ed25519 検証を行う | `voice_report_intake` · `voice_report_verifier.ex` |
| 通報の保管 | world → 私有ストア | 検証後に `voice_reports/<uuid>.bin` として保管。公開 CAS（assets-server）とは別系統で、HTTP の読出口は無い | `clip_store.ex` |
| 接続メタデータ | world 内 | Room Token 発行ごとに、帰属項目と詳細項目（IP・port・証明書指紋・レーティング）を監査ログへ保存する。通常の参照と通報の検証は帰属項目だけを読む。音声・チャット本文は載らない | `audit/connection_audit_log.ex` |

**保証（この図）**: 実装済みの音声送受信・通報・保管の経路と、host を経由しない点。

**非保証**: 実 WAN・実機での口→耳遅延や損失・混雑下の挙動（合成負荷の記録ハーネスは [x0154 Phase 2c](../../../../roadmap/slices/x0154-client-voice-report-ui-and-wan-e2e.md#phase-2c) および [s-1114](../../../../roadmap/slices/voice-safety/s-1114-voice-load-release-and-loss-harness.md) を参照）、ダイレクト P2P、Relay の Zenoh ACL による送信者なりすましの防止。各検証の保証範囲は[信頼境界](../../trust-boundary.md)を参照。
