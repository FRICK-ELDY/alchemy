# L3 — `client/` Cargo workspace

[← relay](08_relay.md) · [次: client/app →](10_client_app.md)

```
client/
├── Cargo.toml          # workspace 定義
├── app/                # 親プロセス VRAlchemy (crate name: client)
├── host-server/        # 子プロセス空間ホスト
├── shared-sim/         # 両者共有シミュレーション
├── zenoh-connect/      # Zenoh セッション open 共通
├── trust/              # Manifest/Presence 信頼ゲート
├── ui-core/ · ui-text/ # Dash 用 UI 基盤
├── vcs-store/          # ローカル Spatial VCS（app 未リンク）
├── e2e-probe/          # 試験用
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
    zc["zenoh-connect"]:::lib
    trust["trust"]:::lib
    uiCore["ui-core"]:::lib
    uiText["ui-text"]:::lib
    vcs["vcs-store"]:::lib

    protocol --> app & host & sim & zc & trust & vcs & probe
    sim --> app & host
    zc --> app & host & trust & probe
    trust --> app
    uiCore --> app & uiText
    uiText --> app
```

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
| `shared-sim/` | Scene Store / Arena / XPBD 周辺の純ロジック |
| `zenoh-connect/` | connect 文字列・TLS/mTLS・allocate ヘルパ |
| `trust/` | seal/attest ゲート（Discard のみ、Leave しない） |
| `ui-core/` | Dash 非依存の決定的 UI view |
| `ui-text/` | フォント atlas / shaper（`ui-core` 上） |
| `vcs-store/` | ローカル VCS + assets push クライアント |
| `e2e-probe/` | ワイヤ結合試験 |

深掘り: [10_client_app.md](10_client_app.md) · [11_host_server.md](11_host_server.md) · [12_shared_sim.md](12_shared_sim.md)
