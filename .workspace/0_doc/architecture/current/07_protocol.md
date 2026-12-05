# L3 — `protocol/`

[← world-server](06_world_server.md) · [次: relay →](08_relay.md)

```
protocol/
├── proto/           # .proto SSoT
├── src/             # alchemy-protocol + 補助モジュール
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

    proto -->|"Port bins"| assets["assets-server"]
    proto -->|"Port bins"| world["world-server"]
```

Elixir はクレートをリンクせず、`blake3-hash` / `vcs-object` / `manifest-seal-hash` を Port で呼ぶ。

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
    end

    host["host-server<br/>network_worker · sim"]
    bus["client/app/bus/"]
    sim["shared-sim"]
    world["world-server<br/>canonical_manifest 等"]

    rf --> host & bus
    ie --> host & bus
    sm --> host & bus & world & sim
    pr --> host & bus
    ed --> host & bus
    ss --> host & sim
```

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

    lib --> wire & httpish & casish
```

| フォルダ/ファイル | 役割 |
|:---|:---|
| `proto/` | ピア間スキーマ（pin 対象） |
| `wire_aead` / `wire_crypto` | Room-key AEAD・Intent/Frame 署名 |
| `host_ipc` | 親 client ↔ host-server IPC |
| `vcs_object*` | Spatial VCS CBOR（content-addressed） |
| `src/bin/` | Elixir Port エントリ |
