# L3 — `protocol/`

[← world-server](06_world_server.md) · [次: relay →](08_relay.md)

```
protocol/
├── proto/           # .proto SSoT
├── src/             # alchemy-protocol + 補助モジュール（音声ワイヤ・通報 intake を含む）
├── src/bin/         # Elixir Port 用 CLI
├── examples/
├── fuzz/ · fuzz-tools/
└── testdata/
```

---

## 誰が参照するか

```mermaid
flowchart TB
    proto["protocol/"]

    proto --> app["client/app"]
    proto --> host["client/host-server"]
    proto --> sim["client/shared-sim"]
    proto --> zc["client/zenoh-connect"]
    proto --> trust["client/trust"]
    proto --> vcs["client/vcs-store"]
    proto --> probe["client/e2e-probe"]
    proto --> audio["client/audio-io<br/>voice-clip · voice-bus<br/>voice-e2e-probe"]

    proto -->|"Port bins"| assets["assets-server"]
    proto -->|"Port bins"| world["world-server"]
```

Elixir はクレートをリンクせず、`blake3-hash` / `vcs-object` / `manifest-seal-hash` / `voice-report-intake` を Port で呼ぶ（`voice-report-intake` は world のみ）。

---

## `proto/` ↔ 実行時コンシューマ

```mermaid
flowchart LR
    subgraph protos["proto/"]
        rf["render_frame.proto"]
        ie["input_events.proto"]
        sm["scene_manifest.proto"]
        pr["presence.proto"]
        ed["edit.proto"]
        ss["sim_state.proto"]
        sc["scrub.proto"]
        au["audio.proto"]
        zo["zoning.proto"]
    end

    host["host-server<br/>network_worker · sim"]
    bus["client/app/bus/"]
    sim["shared-sim"]
    world["world-server<br/>canonical_manifest 等"]
    vbus["client/voice-bus · voice-clip"]
    appInt["client/app<br/>intent_session · spatial_lens"]
    appRep["client/app<br/>voice_report · voice_report_api · room"]
    vprobe["client/voice-e2e-probe"]
    appCr["client/app<br/>content_rating"]
    wmod["world-server<br/>moderation（通報 intake Port）"]

    rf --> host & bus
    ie --> host & bus
    sm --> host & bus & world & sim
    pr --> host & bus
    ed --> host & bus
    ss --> host & sim
    sc --> host & appInt
    au --> vbus & wmod & appRep
    au --> vprobe
    zo -.->|"enum 定義のみ（ワイヤ未搭載）"| world
    zo -.->|"名前を写す"| appCr
```

`zoning.proto` は年齢層・コンテンツレーティングの名前と数値の契約で、実行時は auth JWT の `age_tier`・Room の `content_rating` が **小文字の文字列**（`minor` / `adult`、`all_ages` 等）として使う（auth は同じ文字列を返し、world・client が名前を写す。auth の `age_tier` は `.proto` を参照しない）。ピア間メッセージにはまだ載らない。`audio.proto` の `VoiceReportClip` は Zenoh ではなく **client → world の HTTP 本文**（通報）として使う。

---

## `src/` モジュール群（ワイヤ周辺）

```mermaid
flowchart TB
    lib["lib.rs<br/>PROTOCOL_PIN · prost re-export"]

    subgraph wire["ワイヤ補助"]
        aead["wire_aead"]
        crypto["wire_crypto"]
        limits["decode_limits"]
        gen["generation_gate"]
        edit["edit_field"]
        aw["audio_wire<br/>音声フレーム/チェックポイントの署名"]
    end

    subgraph httpish["HTTP / IPC 契約"]
        pop["http_pop"]
        ipc["host_ipc"]
        ctrl["control_plane"]
        cap["sim_capability"]
    end

    subgraph casish["CAS / VCS（pin 非バンプ）"]
        item["item_ref"]
        vcs["vcs_object · vcs_object_port"]
        sealJ["manifest_seal_json"]
        port["port_framing"]
        demo["demo_scene_vector"]
    end

    subgraph portish["Port 境界（world 専用）"]
        vri["voice_report_intake<br/>通報クリップの境界検査・digest"]
    end

    lib --> wire & httpish & casish & portish
```

| フォルダ/ファイル | 役割 |
|:---|:---|
| `proto/` | ピア間スキーマ（pin 対象） |
| `wire_aead` / `wire_crypto` | Room-key AEAD・Intent/Frame 署名 |
| `audio_wire` | 音声の署名正規バイト（ドメイン接頭辞 `alchemy/audio/v1`）・チェックポイント digest・ゼロアロケーション受信経路 |
| `voice_report_intake` + `bin/voice_report_intake` | 通報 `VoiceReportClip` の上限検査・正規バイト列と digest の生成（署名検証と帰属は world 側） |
| `host_ipc` | 親 client ↔ host-server IPC |
| `vcs_object*` | Spatial VCS CBOR（content-addressed） |
| `src/bin/` | Elixir Port エントリ |
