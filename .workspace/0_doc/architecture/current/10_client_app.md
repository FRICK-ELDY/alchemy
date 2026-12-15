# L4 — `client/app/src`

[← client workspace](09_client_workspace.md) · [次: host-server →](11_host_server.md)

親プロセス。フォルダ／モジュール単位の繋がり。

---

## トップレベルモジュール地図

```mermaid
flowchart TB
    main["main.rs"]

    subgraph surfaceLayer["surface/ — 入出力面"]
        desktop["desktop/"]
        xr["xr/"]
        xrEmu["xr_emu/"]
        hot["hotswitch"]
    end

    subgraph uiLayer["UI"]
        sysui["system_ui/ · dash/"]
        lens["spatial_lens/"]
        vk["virtual_keyboard/"]
        radial["context_radial/"]
        uiCore["alchemy-ui-core / ui-text"]
    end

    subgraph netLayer["ネット・部屋"]
        bus["bus/"]
        room["room.rs"]
        hostSup["host_supervisor.rs"]
        zc["zenoh-connect"]
        trust["alchemy-client-trust"]
        wApi["world_api · world_token · auth · assets_fetch"]
    end

    subgraph renderLayer["描画・予測"]
        wgpu["render_wgpu/"]
        scene["scene/{mod,gpu,tests}.rs<br/>動的 draw uniform（S23）"]
        epoch["epoch_mirror · epoch_view · mvcc_mirror"]
        pred["owned_prediction · pending_local_ops"]
    end

    main --> surfaceLayer & uiLayer & netLayer & renderLayer
    surfaceLayer --> uiLayer & renderLayer
    sysui --> uiCore
    bus --> zc & trust
    room --> hostSup & bus & wApi
```

| モジュール | 保証の要点 | 非保証 |
|:---|:---|:---|
| `spatial_lens/` | Hierarchy / Inspector；**s-716:** 右ペイン「コンポーネントを追加」はレジストリ駆動のカテゴリ→Kind ブラウザ（空カテゴリ非表示）。選択は既存 `InspectorAction::AttachComponent`（Zero-String `binding_id`）。Kind 行は `ChromeAction.field_idx ≥ 64` 予約；非空カテゴリ表示は最大 16 | Resonite 全カテゴリ・Hidden／プラグイン；Web Guest パリティ；親／子作成 UI（[s-717](../../roadmap/slices/world-editing/s-717-entity-create-context-inspector.md)）；非空カテゴリ 16 超・ブラウザ行のスクロール |

---

## `bus/`（Zenoh 購読・送信）

```mermaid
flowchart LR
    mod["bus/mod.rs"]
    wire["wire.rs"]
    frame["frame/"]
    manifest["manifest.rs"]
    presence["presence.rs"]
    input["input.rs"]
    edit["edit.rs"]
    live["liveliness.rs"]

    mod --> wire & frame & manifest & presence & input & edit & live
    wire -->|"alchemy-protocol decode + AEAD"| proto["protocol"]
    manifest & presence -->|"trust gates"| trust["client/trust"]
    edit -->|"EditCommit + edit_log catchup<br/>op_chain_hash"| proto
    frame -->|"SceneSnapshot · visual_overrides"| proto
```

---

## `surface/`（Desktop / XR）

```mermaid
flowchart TB
    mod["surface/mod.rs"]
    desk["desktop/<br/>session_flow · inventory_flow<br/>ime_flow · hotswitch_flow · job"]
    xr["xr/<br/>backend · input · wgpu_* · loco"]
    emu["xr_emu/<br/>試験用エミュ"]
    hs["hotswitch.rs"]
    ime["ime_bridge.rs"]

    mod --> desk & xr & emu & hs & ime
    desk -->|"Join/Host フロー"| room["room / host_supervisor"]
    desk -->|"Dash 操作"| sysui["system_ui"]
```

---

## `system_ui/dash/`（空間メニュー）

```mermaid
flowchart LR
    dash["dash/mod.rs"]
    home["home"]
    worlds["worlds"]
    room["room"]
    inv["inventory"]
    settings["settings"]
    metrics["metrics"]
    chrome["chrome · state"]

    dash --> home & worlds & room & inv & settings & metrics & chrome
    worlds & room -->|"HTTPS"| servers["auth / world / assets"]
```

---

## 外部サーバとのモジュール対応

| app モジュール | 行き先 |
|:---|:---|
| `auth.rs` / `refresh_vault.rs` | `auth-server` |
| `assets_fetch.rs` / `inventory.rs` / `place_read.rs` | `assets-server` · `world-server` place_read |
| `world_api.rs` / `world_token.rs` / `room.rs` | `world-server` |
| `host_supervisor.rs` | 子 `host-server` |
| `bus/*` | Zenoh（`relay-server`）via `zenoh-connect` |
