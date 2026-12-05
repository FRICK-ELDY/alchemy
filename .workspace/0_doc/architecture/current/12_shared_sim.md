# L4 — `client/shared-sim/src`

[← host-server](11_host_server.md) · [README に戻る](README.md)

host-server と client/app の **両方に静的リンク**される純ロジック（ネットワーク I/O なし）。

```
shared-sim/src/
├── lib.rs
├── scene_store/     # SparseSet · LWW · SoftLease · Trash · Snapshot
├── sim_arena/       # 3-face Arena
├── sim_pages/       # MVCC pages · publish bridge
├── avatar_rig/      # 二次ボーン XPBD（host tick 未配線あり）
├── rigid_solver/    # 境界 + Noop
├── bridge.rs · tape.rs · topology.rs · spatial.rs · xpbd.rs
├── slot_graph.rs · slot_undo.rs
├── delta_codec.rs · demo.rs · ids.rs
└── …
```

---

## フォルダ依存（論理）

```mermaid
flowchart TB
    classDef core fill:#b7410e,stroke:#ffd8a8,color:#fff
    classDef phys fill:#9b2226,stroke:#f4a261,color:#fff
    classDef proto fill:#005f73,stroke:#94d2bd,color:#fff

    proto["alchemy-protocol<br/>SceneEntry 等"]:::proto

    subgraph store["状態"]
        ss["scene_store/"]:::core
        slots["slot_graph · slot_undo"]:::core
        ids["ids · demo"]:::core
    end

    subgraph runtime["実行時バッファ"]
        arena["sim_arena/"]:::core
        pages["sim_pages/"]:::core
        bridge["bridge.rs"]:::core
        tape["tape · topology · spatial"]:::core
    end

    subgraph phys["物理（部分配線）"]
        xpbd["xpbd.rs"]:::phys
        avatar["avatar_rig/"]:::phys
        rigid["rigid_solver/"]:::phys
    end

    delta["delta_codec.rs"]:::core

    proto --> ss & ids & delta
    ss --> arena & slots
    arena --> pages & bridge
    pages --> bridge
    xpbd --> avatar
    rigid -.->|"Noop / 未配線"| arena
```

---

## 消費者側からの見え方

```mermaid
flowchart LR
    sim["shared-sim"]

    hostBackend["host-server<br/>sim_backend · sim/"]
    appEpoch["client/app<br/>epoch_* · mvcc_mirror<br/>owned_prediction"]

    sim --> hostBackend
    sim --> appEpoch
```

| サブフォルダ | 保証の要点 | 非保証（現状） |
|:---|:---|:---|
| `scene_store/` | SparseSet・LWW・cycle reject・SoftLease・Trash | ワイヤへのフル StableUuid 移行 |
| `sim_arena/` / `sim_pages/` | 3-face・Carry-Over・MVCC gate | クロスアーキ決定論 |
| `avatar_rig/` / `rigid_solver/` | バッファ／境界型 | host tick 本配線・本求解 |
| `delta_codec/` | PROTOCOL_PIN 準拠量子化 | V_ack/XOR 系 |

Dual-AST Kernel / Rapier 本実装は **未実装**（`lib.rs` Non-guarantees 参照）。
