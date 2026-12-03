# XR Emulator（たたき台）

> **ステータス**: draft（P0–P2 = [x0120](../../roadmap/slices/x0120-xr-frame-core.md) / [x0121](../../roadmap/slices/x0121-xr-emulator.md) / [x0122](../../roadmap/slices/x0122-xr-emulator-script.md) **done**）  
> **対象**: [`client/`](../../../client/)（MPL-2.0）  
> **関連**: [client.md](client.md)（x0053 hotswitch / OpenXR バインド）

## 目的

Linux（Grok bot テスター環境）で、**OpenXR ランタイムも HMD も無しに** XR 経路のロジックを動かし、
TesterPlayer が XR 操作（Dash / Context ラジアル / レーザー / Grab / スティック移動 / ターン）を再現・報告できるようにする。

- `client --xremulator` で起動すると、OpenXR probe を行わず **エミュレータ XR セッション + Desktop companion** で立ち上がる
- Desktop の **F8** は、実機時の「VR ↔ Desktop」切替と同じ操作で「**エミュレータ ↔ Desktop**」を切り替える
- 既存の WebXR（ブラウザ）とは無関係。ネイティブ client の XR 経路を検証する

## 保証すること / しないこと

| 保証する | 保証しない |
|:---|:---|
| `--xremulator` 時は OpenXR loader / ランタイムを **一切ロードしない**（Linux・GPU 無し CI で起動可能） | OpenXR 準拠性（conformance）・ランタイム固有挙動（SteamVR の `should_render=false` 周期、reprojection、session state 遷移の細部） |
| XR スレッドと Desktop companion の **スレッド構成・PresentationGate 経由の要求フラグ**は実機と同一（Zenoh / HTTP は Desktop 正本のまま） | 実 HMD の性能・フレームタイミング・GPU コスト |
| F8 / Settings の hotswitch は実機と **同じ gate（Companion ∧ READY）** を通る | `XR_EXT_user_presence` の実センサ挙動（スクリプトでの合成イベントのみ・P2） |
| XR フレームロジック（Dash 開閉・ラジアル・UI レーザー・ワールドレーザー・Grab・Intent・ターン）は **実機と同じコード**を通る（エミュレータ専用の分岐はバックエンド層に閉じる） | `XR_EXT_render_model` のコントローラ GLB（エミュレータは簡易プロキシ形状のみ） |
| 認証・署名・Room Token・AEAD の検証経路は **変更しない**（エミュレータは入力と表示だけを差し替える） | 認証バイパス・テスト用 Token 発行（**やらない**。`guardrails.mdc`） |
| 入力スクリプト再生（P2）は同一スクリプト・同一 dt で **入力系列が決定的** | ネットワーク・host 物理を含めた E2E 全体の決定性 |

## 現状（変更前）

| 箇所 | 現在の責務 |
|:---|:---|
| `surface/mod.rs` `choose()` | `ALCHEMY_FORCE_DESKTOP` → Desktop、OpenXR probe 成功 → `SurfaceKind::OpenXr` |
| `surface/mod.rs` `run_xr_with_companion` | XR スレッド（`xr::run`）+ Desktop companion（`DesktopRole::Companion`） |
| `surface/hotswitch.rs` `PresentationGate` | `vr_active` / `xr_session_live` / `xr_session_started` / 各種 request フラグ |
| `surface/desktop/hotswitch_flow.rs` | F8 → `toggle_hotswitch_manual`（Companion ∧ READY のみ） |
| `surface/xr/wgpu_session.rs` `run_session` | **OpenXR I/O とフレームロジックが一体**（instance / session / actions / swapchain / 毎フレームの UI・Intent・Grab・描画） |
| `zenoh_connect::early_cli_or_exit` | `-h/--help` 以外の CLI 引数は拒否（`USAGE`: "other CLI flags are not supported"） |

F8 自体は「`vr_active` を反転するだけ」で XR の中身を知らない。したがって **F8 の挙動は変えず、`vr_active` を読む側（XR スレッド）をエミュレータに差し替える**のが最小差分になる。

## 全体構成

```mermaid
flowchart LR
  subgraph main["main thread"]
    Desktop["Desktop companion<br/>(winit, Zenoh 正本)"]
  end
  subgraph xrthread["xr-session thread"]
    Core["XrFrameCore<br/>(バックエンド非依存ロジック)"]
    OXR["OpenXrBackend<br/>(既存 OpenXR I/O)"]
    EMU["EmuBackend<br/>(合成ポーズ・オフスクリーン描画)"]
  end
  Gate["PresentationGate<br/>vr_active / READY / requests"]
  EmuIn["EmuInputState<br/>(キーボード/マウス/スクリプト)"]
  EmuOut["EmuFrameSlot<br/>(最新 eye テクスチャ)"]

  Desktop -- "F8: toggle vr_active" --> Gate
  Gate --> Core
  Core --> OXR
  Core --> EMU
  Desktop -- "vr_active ∧ emulator 時の入力" --> EmuIn --> EMU
  EMU --> EmuOut -- "blit" --> Desktop
```

## CLI / 起動

| 項目 | 仕様（案） |
|:---|:---|
| ビルド | **Cargo feature `xr-emulator`（既定 OFF）でテスター配布版のみ**に含める。`cargo build --release --features xr-emulator`。通常リリースにはエミュレータのコードが入らない |
| フラグ | `--xremulator`（値なし）。`early_cli_or_exit` の許可リストに追加し、feature 有効時のみ `USAGE` に記載。**feature 無しビルドで指定した場合は exit 2**（「このビルドは xr-emulator 無効」と表示。未知フラグ扱いにしない） |
| 環境変数 | 任意で `ALCHEMY_XR_EMULATOR=1` を同義とする（Grok bot の起動スクリプト都合。CLI が正本） |
| 衝突 | `--xremulator` と `ALCHEMY_FORCE_DESKTOP` の同時指定は **exit 2**（黙ってどちらかを勝たせない） |
| `SurfaceKind` | `XrEmulator` を追加。`choose()` はフラグ時に OpenXR probe を **呼ばない** |
| 起動直後 | **実機と同じく `vr_active = true`**（VR ユーザーは起動時点で VR にいる前提）。READY までは Desktop 表示・Desktop が入力所有（実機の SteamVR 待ちと同じ）、READY 後に自動でエミュレータ表示へ。ログインは XR Dash（Step1 / Login → Desktop 委譲）でも F8 → Desktop でもよい |
| READY | エミュレータは Desktop から GPU device を受け取った時点で合成 READY → `mark_xr_started()`。以降 F8 が有効 |
| hotswitch auto | presence 拡張なし扱い（`HotswitchController::new(false, …)`）。auto 切替は起きない。F8 / Settings のみ |

```text
client --xremulator
  └─ surface::run(SurfaceKind::XrEmulator)
       └─ run_xr_with_companion(backend = Emu)   ← 既存関数をバックエンド引数化
            ├─ xr-session thread: XrFrameCore + EmuBackend
            └─ main thread:       desktop::run(.., DesktopRole::Companion)
```

`run_xr_with_companion` の panic 安全（`catch_unwind` + `finish_xr_thread`）・init 失敗時の Solo 相当継続は **そのまま共有**する。

## バックエンド分離（本設計の中核）

エミュレータの価値は「実機と同じ XR ロジックを Linux で通せること」にある。`run_session` を丸ごと複製すると即座に乖離するため、
**先に OpenXR I/O とフレームロジックを分離する**。

### 分割単位（保証の単位）

| モジュール（案） | 保証すること | 知らないこと |
|:---|:---|:---|
| `surface/xr/core.rs` `XrFrameCore` | 1 フレーム分のロジック: Dash toggle、Context ラジアル、レーザー平滑（x00f5）、UI / ワールド hit、Grab、Intent / ターン、overlay 描画指示。`SystemUi` と `SharedState` の pull / push | OpenXR 型（`xr::*`）・swapchain・ランタイム名 |
| `surface/xr/backend.rs` `XrBackend` trait | ライフサイクル（READY / STOPPING / EXIT）、フレーム開始（dt・`should_render`）、入力サンプル取得、eye ターゲット取得、提出 | UI・Intent の意味 |
| `surface/xr/openxr_backend.rs` | 現行 `wgpu_session.rs` の OpenXR 部分（instance / session / actions / spaces / swapchain / `FrameEndGuard` / render model） | — |
| `surface/xr_emu/` | 合成入力・合成ポーズ・オフスクリーン eye テクスチャ・Desktop への受け渡し | OpenXR |

### フレーム入力（データ指向・毎フレーム再利用）

```rust
/// One frame of XR input in stage space. Reused buffer; no per-frame allocation.
#[derive(Clone, Copy, Default)]
pub struct XrInputSample {
    pub head: (Vec3, Quat),
    pub eyes: [XrEyeView; 2],          // pose + fov (tangent half-angles)
    pub aim: [Option<(Vec3, Quat)>; 2], // [left, right]; None = untracked
    pub menu: bool,
    pub context: [bool; 2],
    pub select: bool,
    pub trigger: [f32; 2],
    pub grab: [f32; 2],
    pub stick: [Vec2; 2],
}
```

`XrFrameCore::step(&mut self, input: &XrInputSample, dt: f32, targets: Option<EyeTargets<'_>>)` を 1 フレームの入口とする。
`targets == None`（`!vr_active` / `!should_render`）では現行どおり **Intent 全ゼロ化・dash logic push のみ**。

### 移行手順

1. **P0（挙動不変リファクタ）**: `run_session` から `XrInputSample` 生成部と `XrFrameCore::step` を切り出す。OpenXR 経路の挙動は変えない（Windows + SteamVR で人が回帰確認）
2. **P1**: `EmuBackend` を追加し `--xremulator` を配線
3. **P2**: スクリプト再生・キャプチャ・合成 presence

P0 の副産物として、`XrFrameCore` を **合成 `XrInputSample` でユニットテスト**できる（Linux CI で XR ロジックの回帰が取れる）。

## エミュレータ表示

| 項目 | 仕様（案） |
|:---|:---|
| eye 解像度 | 既定 960×1080 / eye（`ALCHEMY_XR_EMU_EYE=WxH` で変更） |
| 視差 | IPD 0.064 m、対称 FOV 90°（`math::projection_from_fov_default` を再利用） |
| 描画 | 実機と同じ `SceneGpu` dual-eye + `XrOverlays` + `SpatialLensGpu` |
| コントローラ | render model が無いので、aim ポーズに簡易ボックスを描く（emulator 専用プロキシ） |
| Desktop への提示 | `vr_active` ∧ emulator 時、companion 窓は自前の 3D 描画をやめ、`EmuFrameSlot` の最新フレームを blit する。表示は side-by-side 既定、左目のみに切替可 |
| 窓タイトル | `Alchemy Client — XR Emulator (F8 → Desktop)` / `Desktop (F8 → XR Emulator)` |

### GPU の受け渡し（案 A: device 共有で確定）

#### 背景: 実機では GPU device が 2 つある

| 経路 | device の出どころ | 描画先 |
|:---|:---|:---|
| Desktop companion | `scene::create_wgpu_for_window`（窓の surface 用に wgpu が作る） | 窓の swapchain |
| 実機 XR スレッド | `XrWgpuBridge::create`（OpenXR ランタイムが指定する VkDevice を wgpu-hal で包む） | OpenXR swapchain（ランタイムが HMD に出す） |

実機では「XR の絵を窓に出す」必要がないので、2 つの device は互いに独立している。
エミュレータでは HMD の代わりに **窓に XR の絵を出す**ため、XR スレッドが描いたテクスチャを Desktop が読める必要がある。
wgpu のテクスチャは作った device の中でしか使えないため、ここで受け渡し方式を決める必要がある。

#### 案 A: エミュレータが Desktop の device を借りる（確定）

```mermaid
sequenceDiagram
  participant D as Desktop (main thread)
  participant S as EmuGpuHandoff / EmuFrameSlot
  participant E as Emulator (xr-session thread)
  D->>D: create_wgpu_for_window → Device / Queue
  D->>S: Device・Queue の clone と surface format を置く
  E->>S: 受け取るまで待機（READY 前 = Desktop 表示）
  E->>E: eye テクスチャ（スロット 2 枚）・SceneGpu を同じ device 上に作成
  E->>E: 合成 READY（mark_xr_started）
  loop 毎フレーム
    E->>E: XrFrameCore::step → スロット k に両目を描画
    E->>E: queue.submit
    E->>S: 「最新完成 = k」を atomic に書く（submit の後）
    D->>S: 最新完成スロットを読む
    D->>D: そのテクスチャを窓に blit → queue.submit → present
  end
```

- **受け渡すもの**: `wgpu::Device` / `wgpu::Queue` の clone（wgpu 24 では内部が参照カウントで、clone は同じ device を指す）と窓の色フォーマット。テクスチャの中身はコピーしない
- **GPU 側の順序**: 同じ queue に対する `submit` は呼ばれた順に実行され、同一 queue 内の書き込みと読み込みの依存は wgpu が自動で同期する。エミュレータが「submit した後に」スロット番号を公開し、Desktop は「番号を読んだ後に」submit するので、Desktop は必ず描き終わった絵を読む
- **CPU 側の取り決め**: 共有するのは「最新完成スロット番号」だけ（`AtomicU32`）。ロック不要。スロットは 2 枚で足りるが、Desktop の窓が遅い場合でもエミュレータを待たせないよう 3 枚まで増やせる構造にしておく
- **寿命**: device は参照カウントなので、Desktop とエミュレータの両方が手放すまで生きる。終了時は既存の `request_exit` → XR スレッド終了 → join の順のままでよい
- **VRAM**: `SceneGpu` はエミュレータ側にも 1 つ作るので、メッシュは 2 重に載る（実機も device 2 つで 2 重なので同等）

#### 不採用にした案

| 案 | 内容 | 不採用の理由 |
|:---|:---|:---|
| B: 別 device + 読み戻し | エミュレータが自前の device で描き、毎フレーム CPU メモリに読み戻して Desktop に渡し、Desktop が再アップロード | 両目 960×1080 で約 8 MB / フレームを往復コピーする（`implementation.mdc` の zero-copy 方針に反する）。lavapipe 環境では特に重い。**PNG キャプチャ（F9 / スクリプト）だけは**この読み戻しを 1 回だけ行う |
| C: Desktop スレッドで step | XR スレッドを作らず、Desktop の redraw から `XrFrameCore::step` を直接呼ぶ | 最も単純だが、実機のスレッド構成（XR スレッド ↔ Desktop の PresentationGate 越しの要求・競合）を再現しないため、エミュレータで検証したい不具合の一部が出なくなる |

#### 案 A で保証しないこと

- 実機特有の「device が 2 つある」ことに起因する問題（片方だけ device lost 等）は再現しない
- Desktop が device を作り直すケース（現状は起動時 1 回のみ）は想定しない。将来作り直す場合はエミュレータも作り直す

## エミュレータ入力

### P1: 対話入力（companion 窓のキーボード / マウス）

`vr_active` ∧ emulator 時、Desktop の winit 入力は Desktop の Intent / look / Grab / Dash（Esc）/ Context（T・中ボタン）には一切流さず、すべて `EmuInputState` に書く（`DesktopRole::owns_input` が false になる既存の分岐をそのまま使う）。Desktop 側で共通に残すのは F8 だけ。

| 入力 | エミュレート対象 |
|:---|:---|
| マウス移動（look capture 中） | 操作対象（後述）の向き。既定は頭 |
| Tab | 操作対象の切替: 頭 → 右手 → 左手 → 頭 |
| 1 / 2 | 右手 / 左手を「頭の前方に固定」へリセット |
| WASD | 左スティック（移動）。右手を操作対象中は右スティック |
| Q / E | 右スティック X（ターン） |
| 左クリック | Trigger（操作対象の手。頭が対象なら右手） |
| 右クリック | Squeeze（Grip） |
| Space | Select |
| M | Menu（Dash 開閉 = 実機の A / system Menu。A キーは WASD と衝突するため M に割り当て） |
| B / Y | Context ラジアル（右 / 左） |
| F8 | Desktop へ戻る（既存のまま） |
| F9 | キャプチャ（P2） |

手は「頭基準のオフセット + 独自の向き」で保持し、頭を回すと手も追従する（bot がマウスだけで UI レーザーを狙える）。

### P2: スクリプト再生（決定的・bot 向け）

```text
ALCHEMY_XR_EMU_SCRIPT=/path/scenario.jsonl
```

```jsonl
{"t_ms":0,"head":{"pos":[0,1.6,0],"yaw_deg":0,"pitch_deg":0}}
{"t_ms":500,"press":"menu"}
{"t_ms":600,"release":"menu"}
{"t_ms":800,"aim":{"hand":"right","yaw_deg":5,"pitch_deg":-10}}
{"t_ms":1000,"trigger":{"hand":"right","value":1.0}}
{"t_ms":1100,"trigger":{"hand":"right","value":0.0}}
{"t_ms":1500,"capture":"dash_open"}
```

- 時刻は **エミュレータの固定 dt で進む仮想時刻**（壁時計ではない）。同じスクリプトは同じ入力系列になる
- `capture` は `ALCHEMY_XR_EMU_CAPTURE_DIR` に両目 PNG を書く（既存依存 `png` を使用。新規依存なし）
- 合成 presence イベント（`{"presence":false}`）で x0053 の auto 経路も検証できる
- 外部プロセスからのリアルタイム制御（ソケット）は **P3 以降**。入れる場合も Unix domain socket / `127.0.0.1` 限定・既定オフで、秘密を流さない

## Grok bot（Linux）運用イメージ

```text
# GPU 無し環境は Mesa lavapipe（Vulkan ソフトウェア）を想定
client --xremulator        # xr-emulator feature 付きテスター配布版
  1. 起動 → READY 後は XR Emulator 表示（side-by-side）
  2. XR Dash で login → MainHub → Join（XR 経路の検証）
     もしくは F8 → Desktop で login / Join → F8 で XR Emulator に戻る
  3. M で Dash、マウスで右手レーザーを合わせて左クリック … 等
  4. スクリーンショット / F9 キャプチャを Issue に添付
```

Issue テンプレートには「`--xremulator`（エミュレータ由来の可能性）」欄を設け、実機でしか起きない事象と区別する。

## ライセンス・境界

- 追加物はすべて `client/`（MPL-2.0）配下。Proprietary ロジック・新規 crate 依存は不要（`png` / `serde_json` は既存）
- エミュレータは **入力と表示のバックエンド差し替え**に限る。認証・署名検証・Token 経路・Zenoh 正本（Desktop）には触れない

## P0 回帰チェックリスト（Windows + SteamVR 実機・オーナーが全項目を確認）

P0 は「挙動不変」が完了条件。以下を P0 の PR 本文に貼り、全項目にチェックが付くまでマージしない。

| # | 項目 | 期待 |
|:---|:---|:---|
| 1 | 起動 | SteamVR 起動中に `client` → READY 前は Desktop が操作できる → READY 後に VR 表示 |
| 2 | F8 | VR ↔ Desktop が往復でき、切替時に移動 Intent と Grab が解除される |
| 3 | Dash | A / system Menu で開閉。開いている間は移動しない |
| 4 | UI レーザー | ダッシュ開時、ボタンの hover と trigger クリックが効く（Home / Inventory / Room / Settings / Exit） |
| 5 | XR ログイン | XR Dash の Step1 / Login が Desktop に委譲されて成功する |
| 6 | 移動 | 左右 thumbstick Y で aim 方向に前後移動（L+R 加算） |
| 7 | ターン | thumbstick X で Snap 30°、Settings で Smooth に切替後も動く |
| 8 | Grab | ダッシュ閉・ヒット中に squeeze で掴む / 離す。squeeze 無しの Select でも掴める |
| 9 | Context ラジアル | B / Y で開く、反対の手で再配置、外れると閉じる、Grab 中の Save が Drive に入る |
| 10 | レーザー平滑 | 手を速く振ってもレーザーが破綻しない。F8 復帰直後に古い向きが残らない |
| 11 | コントローラ表示 | render model（GLB）が表示され、トリガー / スティックが動く |
| 12 | 仮想キーボード | XR のテキスト入力欄で公式 KB が出て入力できる |
| 13 | KeyStale | Room 鍵更新時に XR に overlay が出て、Rejoin / Leave が Desktop 経由で動く |
| 14 | Exit | XR Dash の Exit で client と supervised host が終了する |

自動化できる部分は P0 で `XrFrameCore` のユニットテスト（合成 `XrInputSample`）として足し、実機確認はレンダリングとランタイム依存部分に絞っていく。

## 決定事項

| # | 事項 | 決定 |
|:---|:---|:---|
| 1 | ビルド | Cargo feature `xr-emulator`（既定 OFF）でテスター配布版のみ |
| 2 | GPU 受け渡し | 案 A（Desktop の device を共有・zero-copy） |
| 3 | 初期表示 | 実機と同じ VR 表示（`vr_active = true`）で起動 |
| 4 | P0 回帰確認 | オーナーが上記チェックリストを全項目確認 |
| 5 | キー割り当て | エミュレータ表示中（`vr_active` ∧ emulator）は Desktop の既存バインド（Esc / T / WASD / Space / C / マウスルック / Grab）を **完全に無効化**し、エミュレータ用の割り当てだけを有効にする。F8 のみ共通 |
| 6 | CI | `XrFrameCore` の **ユニットテストのみ**（合成 `XrInputSample`・GPU 不要）を `rust-ci.yml` の既存 client ジョブに載せる。描画込みスモーク（lavapipe）は行わない。`xr-emulator` feature の有無の両方で `cargo check` / `clippy` を通す |
| 7 | Linux の Vulkan | Grok bot 環境は **Vulkan 1.4 が利用可能**。Desktop の既存バックエンド（Vulkan / DX12 / Metal）のままでよく、GL バックエンドの追加は不要 |
| 8 | 検証の主眼 | エミュレータの主目的は **操作まわり（入力 → Dash / レーザー / Grab / 移動 / ターン / Context）** の検証。描画品質・GPU 性能は対象外 |

## 未決事項

なし（P0–P2 = x0120 / x0121 / x0122 **done**）。
