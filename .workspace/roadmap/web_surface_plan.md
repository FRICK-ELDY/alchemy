# Alchemy — Web Surface 計画

* **種別**: クライアント全体をブラウザ（wasm + WebGPU / WebXR）で動かすための計画。Dash だけの話ではない
* **状態**: 構想（実装スライス未発行）。前提となる未決事項が多いため、本文書は「決まっていること」と「決めるべきこと」を分けて書く
* **前提**: [dash_ui_foundation.md](dash_ui_foundation.md)（ui-core / ui-text が wasm でビルドでき、時計・ファイル・スレッドを外から注入する契約）

---

## 0. 保証すること / 保証しないこと

| 保証する（foundation 側で守る契約） | 保証しない（この文書で今後設計する） |
|:---|:---|
| ui-core と ui-text が `wasm32-unknown-unknown` でビルドできる（CI で確認） | クライアント全体が wasm で動くこと |
| ui-core は時計・ファイル・スレッドを持たず、ホストから注入される | ネットワーク（`zenoh`）の Web 対応 |
| ui-wgpu は wgpu の WebGPU バックエンドで動く形を保つ | 配布方法・ホスティング |

---

## 1. 現状

クライアント全体は、まだ wasm で動かない。主な障害は次のとおり。

| 障害 | 内容 |
|:---|:---|
| ネットワーク | `zenoh` のブラウザ対応（WebSocket / WebTransport 経由など）が未検討 |
| XR | OpenXR はブラウザにない。WebXR に置き換える必要がある |
| ファイル IO | ディスクキャッシュを前提にしたコードがある |
| スレッド | ブラウザのスレッドは Web Worker と SharedArrayBuffer（COOP / COEP ヘッダが必要）に限られる |

---

## 2. 構成

```mermaid
flowchart TB
    subgraph browser [ブラウザ API]
        WebGpu["WebGPU"]
        WebXr["WebXR"]
        Dom["DOM: canvas, 見えない textarea"]
        Idb["IndexedDB"]
        Worker["Web Worker"]
    end
    subgraph websurface [Web Surface 層]
        Input["入力: マウス, タッチ, XR コントローラを panel UV へ"]
        Ime["IME ブリッジ: composition イベント"]
        Store["キャッシュ: IndexedDB"]
        Jobs["重い処理: Worker"]
    end
    subgraph shared [共通コア - foundation]
        Core["ui-core / ui-text"]
        Gpu["ui-wgpu"]
    end
    Dom --> Input
    WebXr --> Input
    Dom --> Ime
    Input --> Core
    Ime --> Core
    Core --> Gpu
    Gpu --> WebGpu
    Gpu --> WebXr
    Store --> Idb
    Jobs --> Worker
    Core -.->|"アトラス生成を依頼"| Jobs
    Jobs -.->|"結果を保存"| Store
```

---

## 3. Web 固有の項目（方針）

| 項目 | 方針 |
|:---|:---|
| 描画 | wgpu の WebGPU バックエンド。XR は WebXR のレイヤーに描く |
| IME | 見えない `textarea` 要素にフォーカスを置き、composition イベント（開始・更新・確定）をコアのテキスト入力へ渡す。ブラウザの IME をそのまま使う定番の方法 |
| アトラスのキャッシュ | IndexedDB に `(font blake3, generator version, params)` をキーに保存する（[user_font_plan.md](user_font_plan.md) と同じキー） |
| 重い処理 | フォントのアトラス生成などは Web Worker で行い、メインスレッドを止めない |
| 入力 | マウスとタッチの座標を panel UV に変換する（foundation §4.2 と同じ契約）。タッチは hover がないので、押下で hover を兼ねる |
| Density | タッチ端末は `comfortable`（最小ヒット 40dp）を既定にする |

---

## 4. 決めるべきこと（未決）

| 項目 | 論点 |
|:---|:---|
| ネットワーク | `zenoh` をブラウザから使う方法（WebSocket / WebTransport のブリッジ、または別の経路） |
| 認証 | ブラウザでのトークン保管（Cookie / メモリ）と、既存の JWT・Room Token の流れとの整合 |
| 配布 | 静的ホスティング、COOP / COEP ヘッダ、wasm のサイズ予算 |
| 物理・シミュレーション | host-server をブラウザ内で動かすか、常にリモートにするか |
| アセット | assets-server からの取得（CORS・署名 URL の扱い） |

---

## 5. 段階（構想・未発行）

| 段階 | 内容 | 前提 |
|:---|:---|:---|
| W0 | ui-core / ui-text の wasm ビルドを CI に入れる | foundation F1 |
| W1 | Dash だけをブラウザの canvas に表示するデモ（ネットワークなし） | foundation F2・F2.5 |
| W2 | IME ブリッジ・IndexedDB キャッシュ・Worker | W1 |
| W3 | ネットワーク方針の決定と接続 | §4 の決定 |
| W4 | WebXR | W3 |

---

← [Dash UI 土台](dash_ui_foundation.md) · [目次](README.md)
