# Alchemy Dash — UI 土台（Foundation）設計正本

* **種別**: 体験本線 **U 帯の土台設計**（[dash_single_board_plan.md](dash_single_board_plan.md) の P1〜P6 を満たす具体設計）
* **状態**: F0 設計正本。[x00f7](slices/x00f7-ui-core-f1.md) **F1 done**。[x00f8](slices/x00f8-ui-instanced-f2.md) **F2 done**。[x00f9](slices/x00f9-ui-text-f2.5.md) **F2.5 done**。[x00fa](slices/x00fa-ui-desktop-hit-f3.md) **F3 done**。[x00fb](slices/x00fb-ui-settings-view-f4.md) **F4.1 done**。[x00fc](slices/x00fc-ui-home-exit-view-f4.md) **F4.2 done**。[x00fd](slices/x00fd-ui-mainhub-room-inventory-f4.md) **F4.3 done**。[x00fe](slices/x00fe-ui-text-cjk-t2.md) **T2 done**。[x00ff](slices/x00ff-ui-paint-adapter-removal-f4.md) **F4 完了 done**。[x0100](slices/x0100-ui-context-radial-view.md) **radial view done**。[x0101](slices/x0101-ui-official-virtual-keyboard.md) **公式仮想 KB done**。[x0102](slices/x0102-ui-xr-ime-candidate-bridge.md) **XR IME done**。[x0103](slices/x0103-ui-spatial-lens-view-f5.md) **F5.1 done**。[x0104](slices/x0104-ui-lod1-bake-f5.md) **F5.2 done**
* **前提**: [dash_single_board_plan.md](dash_single_board_plan.md)（P1〜P6・x00f6 の禁止パターン） · [Spatial Lens 設計](alchemy_zero_base_spatial_ui_lens_uix_architecture.md)（`GpuUiPrim` / `GpuPanelHeader` / LOD の契約）
* **切り出した計画**: [user_font_plan.md](user_font_plan.md)（ユーザーフォント） · [web_surface_plan.md](web_surface_plan.md)（Web Surface）
* **ライセンス**: 新設クレートは `client/` 配下の MPL-2.0（② 必須コア）

---

## 0. この文書が保証すること / 保証しないこと

| 保証する | 保証しない |
|:---|:---|
| Desktop と Native XR で同じ見た目・同じ操作感・同じレイアウト契約 | Web クライアント全体の動作（→ [web_surface_plan.md](web_surface_plan.md)） |
| 描画経路が 1 本であること（P2） | ユーザーが持ち込んだフォントの扱い（→ [user_font_plan.md](user_font_plan.md)） |
| dirty でないフレームの CPU コストとアロケーションがゼロ（P4） | 完全なシェーピング・Bidi・TSF 専用 IME 完全パリティ・ユーザー自作 KB（Fc/U2） |
| ヒット矩形と描画矩形が同じノードから出ること（P3） | Resonite 流のユーザー編集可能な Slot ツリー UIX（U2 の範囲） |
| ui-core が wasm でビルドできること | |

---

## 1. 現状（2026-11-29 時点の調査）

| 項目 | 現状 | 問題 |
|:---|:---|:---|
| レイアウト | `client/app/src/system_ui/dash.rs`（4182 行）の `rebuild_*` に手続き座標（`TOP_H=44` 等） | flex・余白の概念がない。ページを増やすほど肥大化する |
| 描画 | ~~`rasterize_cpu`~~ → **x00f8 S3** / **x00ff**: `paint` + `SpatialLensGpu`（1 prim = 1 quad）。文字は **x00f9** `ui-text` + **x00fe** Tier2 CJK | 未マップ Icon は placeholder。角丸・ガラスは Theme 以降で本線化 |
| 表示 | XR=頭前空間板 / Desktop=画面空間正射影（[x00fa](slices/x00fa-ui-desktop-hit-f3.md)）。同一 `SpatialLensGpu` | GPU dirty/partial は **S4 done**。Dash chrome/page は AdaptedLayout（[x00ff](slices/x00ff-ui-paint-adapter-removal-f4.md)） |
| 再構築 | hover が変わるたびに全体を `rebuild`。ページ本文は時計/FPS では組み直さない（[x00fb](slices/x00fb-ui-settings-view-f4.md)–[x00fd](slices/x00fd-ui-mainhub-room-inventory-f4.md)） | hover 色の prim 部分更新は未（InteractionState） |
| Spatial Lens | `instanced_prim.wgsl`（1 prim = 1 quad）。旧 `uber_sdf` 削除済（x00f8 S4） | — |
| ID | `system_ui/layout.rs` に Dash 固有の `WidgetId`（100 個以上） | 汎用層が Dash の固有概念を知っている |

---

## 2. レイヤー構成

```mermaid
flowchart TB
    subgraph app [client/app - Dash を知る]
        DashState["SharedDashLogic / DashViewState"]
        Pages["pages: view 関数"]
        Map["WidgetId と NodeKey の対応, UiEvent から UiAction へ"]
    end
    subgraph core [ui-core - Dash を知らない, wasm でビルド可能]
        Builder["UiBuilder"]
        Comp["Components"]
        Theme["Theme tokens"]
        Interact["Interaction と Tween"]
        Out["PaintList + HitList"]
    end
    subgraph text [ui-text]
        Shaper["TextShaper 実装, glyph atlas"]
    end
    subgraph gpu [ui-wgpu - 意味を知らない]
        Pipe["Instanced pipeline: 1 prim = 1 quad"]
    end
    subgraph surface [Surface]
        Desk["Desktop: 画面空間の正射影"]
        Xr["XR: ワールド内パネル"]
    end
    DashState --> Pages --> Builder
    Theme --> Comp --> Builder
    Builder --> Out
    Interact --> Out
    Shaper --> Out
    Out --> Pipe
    Pipe --> Desk
    Pipe --> Xr
    Out -->|"UiEvent"| Map
```

| 層 | 置き場所（予定） | 知ってよいこと | 知ってはいけないこと |
|:---|:---|:---|:---|
| app | `client/app/src/system_ui/` | Dash のページ・状態・`UiAction` | 座標の手書き・GPU の詳細 |
| ui-core | `client/ui-core`（`alchemy-ui-core`） | 汎用コンポーネント・トークン・レイアウト・interaction | Dash 固有の概念・GPU・時計・ファイル・スレッド |
| ui-text | `client/ui-text`（`alchemy-ui-text`） | フォント・シェーピング・アトラス | UI の意味 |
| ui-wgpu | `client/ui-wgpu`（`alchemy-ui-wgpu`） | `GpuUiPrim` / `GpuPanelHeader` の描画 | UI の意味・レイアウト |
| Surface | `client/app/src/surface/` | ポーズ・ray・画面座標から panel UV への変換 | UI の意味 |

---

## 3. 描画契約

**決定（#574 改訂）: サーフェス特性と更新頻度に応じて「等倍表面キャッシュ（Desktop）」と「直接インスタンス描画（XR 近距離）」を使い分け、動的 HUD を静的層から分離する。**

理由:
- **XR（将来の Resonite 方式可動ボード含む）**: 近距離・斜め閲覧では MSDF の鮮鋭度が命のため、作業距離（`LOD0`）は直接インスタンス描画を維持する。静的層（`chrome + page + popup`）と動的 HUD 層（時計・FPS・ボイスメーター）を分離し、1〜10Hz 更新で静的層を再パックせず末尾部分更新（`PrimUploadPlan::Partial`）に抑える。中距離は汎用表面キャッシュ（`LOD1` / mipmap 対応）へフォールバック可能。
- **Desktop**: 2D 画面空間の固定正射影であり、物理表示ピクセル `(fit.pw, fit.ph)` と 1:1 の `surface_format`（sRGB 一致）オフスクリーンテクスチャへ静的層を dirty 時のみベイクし、毎フレーム 1 quad で合成する。直接描画とピクセル単位で同一の鮮鋭度・ガンマを保ちながら、3〜4x のオーバードローとクリーンフレームでの静的 prim コピー・比較・GPU 転送をゼロにする（`llvmpipe` / 統合 GPU 対策）。動的 HUD 層のみを極小オーバーレイとして上に重ねる。

### 3.1 規則

- **CPU 側**（view / layout / paint / instance 書き込み）: 静的層（`chrome_view` / `page_view` / `popup_view`）と動的 HUD 層（`hud_view`: 時計・FPS・ボイスメーター）を分離し、各層 dirty のときだけ動く。クリーンフレームの CPU コストとアロケーションはゼロ
- **GPU 側**:
  - **Desktop**: 静的層は dirty 時のみ `surface_format` 一致のオフスクリーン `SurfaceCacheSlot` へベイクし、通常フレームは 1 quad 合成＋動的 HUD のみ直接描画。画面空間 2D オーバーレイには depth shell パスを省略する
  - **XR**: 毎フレーム `GpuPanelHeader` の pose を更新し、静的プリム（先頭）＋動的 HUD プリム（末尾）を単一パネルで直接描画する（同一平面 Z ファイティング回避＋HUD 更新時の部分転送）
- **シェーダ**: 1 prim = 1 quad（自分の bbox だけをシェーディング）。角丸・枠線・グローなしの単色矩形は `UiPrimKind::FlatRect` 高速パス、不可視ヒットパッド（`alpha == 0 && border_alpha == 0`）は GPU プリムから除外する。AA は `fwidth` の画面空間幅で行う。全 prim を全画素でループする方式は禁止（P5）
- **重ね方**: パネル内は奥の要素から手前へ、描く順番で重ねる。要素ごとの depth write はしない（同一平面なので Z ファイティングになる）。3D 空間パネル（XR・Spatial Lens）は描き終えた直後に外枠の形だけを depth に 1 回書く（**depth 封じ**）。半透明パネルは **view-space Z の back-to-front（BTF）を優先**する。BTF 下では「手前を先に描いて奥の FS を Early-Z で落とす」節約は **非保証**（合成正しさが先）。depth shell の読み手は、同フレームの後続ワールド／不透明、および最終 depth の一貫性
- **DrawCall**: パネル 1 枚につき color（＋3D パネルのみ直後の depth shell）。半透明のパネルは奥から順に描く（「全パネルで 1 DrawCall」は Z ソートと両立しないので目標にしない）
- **透明**: 背景板は α 0.92 程度のダークスモーク。背景ぼかし（backdrop blur）は使わない
- **Desktop**: 画面空間の正射影で描く（ポーズが単位行列の特別な場合）。dp に DPR を掛け、辺を画素グリッドにスナップする。1px の枠線がにじまない。`ALCHEMY_MAX_FPS` 設定時のみ `ControlFlow::WaitUntil` でペーシング可能（既定未設定＝従来どおり `Poll`）
- **XR**: ワールド内のパネルとして描く（頭前アンカーまたはワールドアンカー）

### 3.2 LOD

| LOD | 条件 | 描き方 | 導入 |
|:---|:---|:---|:---|
| LOD0 | 作業距離 | 直接インスタンス描画 | F2 |
| LOD1 | 中距離 | 同じパイプラインで描画先をパネルテクスチャ（mip 付き）に切り替えてベイクし、1 quad で表示 | **F5**（Dash は常に目の前なので不要） |
| LOD2 | 遠距離・裏面 | ガラス板 1 quad のみ | F2 |

LOD の切り替えにはヒステリシスを持たせ、境界でのちらつきを防ぐ。

### 3.3 更新量

1 prim = 64 バイト。Dash の実際の規模は 1500 prim 前後（約 96KB）、上限は 6000 prim（約 384KB）。

| 変化 | 書き込み範囲 | 目安 |
|:---|:---|:---|
| 構造変化・文字の変化 | そのパネルのインスタンス列すべて | 約 100KB（まれ） |
| hover・press・トゥイーン | 該当ノードの prim の範囲だけ | 数百バイト〜数 KB |
| 変化なし | なし | 0 |

範囲だけを書き直すため、PaintList はノードごとの prim の範囲（開始位置と個数）を記録する。

### 3.4 図: 描画経路と LOD

```mermaid
flowchart LR
    Paint["PaintList - dirty 時のみ"] --> Inst["Instance buffer: GpuUiPrim 64B"]
    Header["GpuPanelHeader: pose, LOD - 毎フレーム"] --> Pipe
    Inst --> Pipe["パネルごとに 1 DrawCall, 奥から手前へ"]
    Pipe --> Lod{"LOD"}
    Lod -->|"LOD0"| Direct["直接描画, color 直後に外枠 depth 封じ 1 回"]
    Lod -->|"LOD2"| Plate["ガラス板 1 quad"]
    Lod -->|"LOD1"| Bake["パネルテクスチャへベイク"]
```

### 3.5 図: フレームごとの流れ

```mermaid
flowchart TB
    Frame["フレーム開始"] --> Q{"何が変わった?"}
    Q -->|"state version"| View["view 再実行, layout / paint ハッシュ比較"]
    Q -->|"hover, press, focus, tween"| Rep["該当ノードの paint のみ"]
    Q -->|"何も変わらない"| Zero["CPU ゼロ"]
    View -->|"layout が変化"| Full["layout, paint, パネル全体を write_buffer"]
    View -->|"paint のみ変化"| Rep
    Rep --> Part["該当 prim 範囲だけ write_buffer"]
    Full --> Draw["GPU 描画"]
    Part --> Draw
    Zero --> Draw
```

---

## 4. ID とページ API

**決定: ui-core は Dash を知らない。ID はホストが決める不透明なキーにする。ページは宣言的な `view` 関数で書き、interaction 状態はコアが持つ。**

- **`NodeKey(u32)`**: ホストが決める不透明なキー。`GpuUiPrim.binding_id` にそのまま載る。リストの行は `ui.key(row_id)` のように、親のキーと行 ID からキーを作る
- **`WidgetId`**: 現行 `layout.rs` の Dash 固有 `WidgetId` は `client/app` 側に残し、`NodeKey` へ変換して渡す
- **ページ**: `fn view(state: &DashViewState, ui: &mut UiBuilder)`。座標は書かない
- **`view` を呼ぶ条件**: ホストの状態バージョンが変わったときだけ。毎フレームは呼ばない
- **interaction**（hover / press / focus）: コアが `NodeKey` ごとに持ち、コンポーネントの見た目に反映する。ページ側は hover を扱わない。hover が変わっても `view` は再実行しない
- **変化の検出**: ノードごとに layout ハッシュ（サイズや並びに効く値）と paint ハッシュ（色や文字）を持つ。layout が変われば再レイアウト、paint だけなら再ペイント、どちらも同じなら何もしない
- **イベント**: `UiEvent { key: NodeKey, kind: Hover | Press | Click | Scroll | Focus }` を返すだけ。`UiAction` への対応づけはホストが行う
- **コンポーネント**（Btn / Card / Tabs / Badge / Toggle / Slider / Input / List / ScrollArea）はコアに置く。汎用部品なので固有概念には当たらない
- **Slot ツリー UIX との関係**: これはシステム UI 用の宣言ビルダであり、ユーザーが編集できるスロット木ではない。[feel_edit_experience.md](feel_edit_experience.md) の「U2 より前に Resonite 流 Slot ツリー UIX を再発明しない」には抵触しない

### 4.1 図: イベントの往復

```mermaid
sequenceDiagram
    participant Surface as Surface
    participant Core as ui-core
    participant App as client/app
    Surface->>Core: ray を panel UV に変換して pointer を渡す
    Core->>Core: HitList で NodeKey を特定し interaction を更新
    Core-->>Surface: hover のみなら該当 prim 範囲を再ペイント
    Core->>App: UiEvent Click を NodeKey 付きで返す
    App->>App: UiAction に変換, state 更新, version を上げる
    App->>Core: view を再実行
```

### 4.2 図: 入力の統一

```mermaid
flowchart LR
    Mouse["Desktop マウス"] --> Uv["panel UV"]
    Laser["XR レーザー"] --> Ray["ray と panel 平面の交差: hit.rs を共有"]
    Ray --> Uv
    Uv --> Dp["dp"]
    Dp --> Hit["HitList.hit_test"]
    Hit --> Ev["UiEvent"]
```

Desktop は画面空間の正射影なので、マウス座標から UV への変換は割り算だけで済む。XR は `spatial_lens/hit.rs` の OBB → UV を共有する。

---

## 5. デザインシステム

役割ごとに一番強いものを採る組み合わせ案。**具体的な値の正本はこの文書のトークン表 1 か所**とし、参照元は由来としてのみ記す。

| 役割 | 採用元 | 内容 |
|:---|:---|:---|
| 色 | Radix Colors 式 | 1 色を 12 段階に分け、段階ごとに用途を固定する |
| 色の役割名 | daisyUI | `base-100/200/300`, `primary`, `neutral`, `content` などを段階への対応づけとして残す |
| 操作状態（画像タイルのみ） | Material 3 の状態レイヤー | hover 8%、押下 12% を重ねる |
| 目盛り | Tailwind | spacing・radius・文字サイズ |
| 見た目の方向性 | shadcn/ui | 無彩色ベース、控えめな枠線、抑えたアクセント、広めの余白 |
| 空間の寸法 | Meta（dmm）、visionOS HIG | VR での大きさの単位、最小ヒットサイズ、快適に見える範囲（考え方のみ） |

### 5.1 色スケールの段階と用途

スケール: `gray`（無彩色）、`accent`、`danger`、`success`、`warning`。ガラス板の上では各スケールの alpha 版を使う。

| 段階 | 用途 | daisyUI 役割名との対応 |
|:---|:---|:---|
| 1〜2 | 背景（パネル・シェル） | `base-100` = gray 1、`base-200` = gray 2 |
| 3 | 部品の背景（通常） | `base-300` = gray 3 |
| 4 | 部品の背景（hover） | — |
| 5 | 部品の背景（押下・選択） | — |
| 6〜7 | 枠線（控えめ / 通常） | — |
| 8 | 枠線（強調）・focus リング | — |
| 9〜10 | 塗り（通常 / hover） | `primary` = accent 9 |
| 11 | 低コントラストの文字 | `neutral-content` = gray 11 |
| 12 | 高コントラストの文字 | `base-content` = gray 12 |

- **操作状態**: 部品の背景は段階で表す（3 → 4 → 5）。状態レイヤーは段階を持たないもの（画像のタイルやサムネイル）にだけ使う。同じ状態を 2 つの仕組みで表さない
- **focus**: 色ではなくリング（段階 8、2dp の外枠）で表す
- **奥行き**: 影ではなく段階（1 → 2 → 3）で表す。VR と Quest 級でも軽い
- **既存トークンの移行**: `spatial_lens/glass.rs` の `SHELL_FILL` / `CARD_FILL` / `CONTROL_*` / `TEXT` / `MUTED` / `ACCENT` / `DANGER` は、上の段階へ写す。具体的な色の値は F1 で確定し、Radix の値をそのまま使う場合は帰属表記を付ける

### 5.2 目盛り

| 種別 | トークン | 値 |
|:---|:---|:---|
| spacing | `space-1` 〜 `space-16` | 4dp 刻み（`space-1` = 4dp、`space-4` = 16dp） |
| radius | `sm` / `md` / `lg` / `xl` / `2xl` / `full` | 2 / 6 / 8 / 12 / 16 dp / 半円 |
| 文字サイズ | `xs` / `sm` / `base` / `lg` / `xl` / `2xl` | 12 / 14 / 16 / 18 / 20 / 24 dp |
| 枠線 | `border` / `border-2` | 1 / 2 dp |

既存の半径（`CONTROL_RADIUS` 6、`CARD_RADIUS` 8、`SHELL_RADIUS` 14）は、それぞれ `md`、`lg`、`xl`（12）に写す。シェルは 14 から 12 に変わる。

### 5.3 Density（空間の寸法）

| Density | 用途 | dp の定義 | 最小文字 | 最小ヒット |
|:---|:---|:---|:---|:---|
| `compact` | Desktop | 1dp = 1 論理 px | `xs`（12dp） | 24dp |
| `comfortable` | Desktop（大画面）・タッチ | 1dp = 1 論理 px | `sm`（14dp） | 40dp |
| `vr` | XR | 1dp = 1 dmm（1m 先で 1mm に見える大きさ） | `base`（16dmm） | 44dmm |

レイアウトは Density をまたいで共通。Density が変えるのは最小値の引き上げだけにする。

### 5.4 モーション

| トークン | 値 |
|:---|:---|
| `duration-fast` | 90ms |
| `duration-base` | 150ms |
| `duration-slow` | 250ms |
| `ease-out` | cubic-bezier(0, 0, 0.2, 1) |
| `ease-in-out` | cubic-bezier(0.4, 0, 0.2, 1) |

### 5.5 図: デザインシステムの階層

```mermaid
flowchart TB
    Scale["Radix 式 12 段階: gray, accent, danger, alpha"] --> Roles["役割名: base, primary, neutral, content"]
    Roles --> Comp["Components - shadcn 風"]
    Metric["Tailwind 目盛り: space, radius, text"] --> Comp
    Layer["状態レイヤー: 画像タイルのみ"] --> Comp
    Density["Density: dmm 基準"] --> Comp
    Comp --> Page["Dash pages"]
```

### 5.6 ライセンスと参照の扱い

- shadcn/ui と Radix Colors は MIT、Material は Apache-2.0。いずれも MPL-2.0 のコアに取り込める。値をそのまま使う場合は、この文書とコードに帰属表記を残す
- Apple（visionOS HIG）と Meta のガイドラインは考え方だけを参照する。素材・アセット・名称は使わない

---

## 6. モーション

**決定: アニメーションできるのは paint の値だけにする。アニメーション中のノードがある間だけ、そのノードの prim 範囲を毎フレーム書き直す。**

- アニメーション可能な値: 色・不透明度・小さな translate と scale。幅や高さなど layout の値は動かさない（毎フレームの再レイアウトを禁止する）
- コアは SoA のトゥイーン表（`key`, `prop`, `from`, `to`, `t0`, `dur`, `ease`）を持つ。時刻はホストが `now` として渡す（コアは時計を持たない）
- 同時トゥイーンは 1 パネルあたり 64 本まで。表が空になれば CPU ゼロに戻る
- 構造変化（タブ切り替えなど）は、新旧のサブツリーを不透明度と translate でクロスフェードする（layout は 1 回だけ）
- LOD2 と「動きを減らす」設定では、トゥイーンを即座に終端値にする。パネル自体を大きく動かす演出はしない（酔い対策）
- キャレットの点滅もトゥイーン 1 本として数える

```mermaid
flowchart LR
    Ev["hover 開始"] --> Tw["トゥイーン表に追加: key, color, 150ms"]
    Tw --> Tick{"フレームごと: 表は空?"}
    Tick -->|"空でない"| Part["該当 prim 範囲だけ write_buffer"]
    Part --> Tick
    Tick -->|"空"| Idle["CPU ゼロに戻る"]
```

---

## 7. レスポンシブ

**決定: パネルの大きさは dp 単位で可変にし、Tailwind と同じブレークポイントでレイアウトを切り替える。**

- `PanelSize { w_dp, h_dp }`。固定の 960x540 はやめる
  - Desktop: ウィンドウの論理サイズ（物理 px / DPR）
  - XR: パネルの物理サイズと距離から dmm で決める
- ブレークポイント（パネル幅で判定）

| トークン | 幅 | Dash のレイアウト |
|:---|:---|:---|
| `base` | 640dp 未満 | 1 カラム・下タブ |
| `sm` | 640dp 以上 | 1 カラム・下タブ（余白を広げる） |
| `md` | 768dp 以上 | 2 カラム（リスト + 詳細）・下タブ |
| `lg` | 1024dp 以上 | サイドバー + 2 カラム |
| `xl` | 1280dp 以上 | サイドバー + 2 カラム（最大幅で中央寄せ） |

- 値は `Resp<T> { base, sm, md, lg, xl }` で持つ。ブレークポイントが変わると layout ハッシュが変わり、再レイアウトになる
- リサイズ中の再レイアウトは 1 フレームに最大 1 回にまとめる

---

## 8. Spatial Lens との統合

**決定: 2 つの UI 系が並ぶ期間を作らない。トークンは F1、描画は F2 で一本化する。**

- **F1**: `glass.rs` の色・半径・LOD2 の値を Theme に吸収する。`glass.rs` はトークンを持たなくなる
- **F2**: 1 prim = 1 quad のインスタンス描画を Dash と Spatial Lens の共通パイプラインにし、`fs_uber_sdf` の prim ループを廃止する（**done** · x00f8）。`GpuUiPrim` のデータ形は変えないので、`extract.rs` はそのまま動く
- **F3**: レーザーヒットの `spatial_lens/hit.rs`（OBB → UV）を Dash の入力と共有する（**done** · x00fa）。Desktop は画面空間正射影＋IME 受け口
- **F5.1** ([x0103](slices/x0103-ui-spatial-lens-view-f5.md) **done**): `extract.rs` を Dash と同型の `AdaptedLayout` view へ（真の `UiBuilder` スタックは非保証）
- **F5.2** ([x0104](slices/x0104-ui-lod1-bake-f5.md) **done**): LOD1（中距離パネルテクスチャベイク）を追加する

```mermaid
flowchart LR
    F1["F1: glass.rs のトークンを Theme へ"] --> F2["F2: 共通 instanced pipeline, prim ループ廃止"]
    F2 --> F3["F3: hit.rs を Dash と共有"]
    F3 --> F51["F5.1: extract を AdaptedLayout へ"]
    F51 --> F52["F5.2: LOD1"]
```

---

## 9. 文字

**決定: glyph prim は 2 種類のアトラスのどちらかを参照する。描画経路は 1 本のまま。**

| アトラス | 用途 | 理由 |
|:---|:---|:---|
| MSDF | VR の文字・大きな見出し・アイコン | 距離や角度が変わってもくっきり見える |
| サイズ指定のラスタ（グレースケール） | Desktop の小さい文字（おおむね 20px 未満）・CJK | MSDF は小さいサイズで輪郭が甘くなり、複雑な字形は潰れる |

- どちらを使うかは、コアではなく `ui-text` が、画面上の px と文字種から決める。XR でも、遠くて小さく見える場合はラスタを選んでよい
- アトラスの種別は `GpuUiPrim` の glyph の payload に持つ
- `TextShaper` トレイトはコアに置き、実装は `ui-text` に置く。出力は SoA の `ShapedRun`（`glyph_id`, `font_id`, `x`, `advance`, `cluster`）
- 計測のキャッシュ: `(text hash, font, size)` をキーにした LRU を持ち、再レイアウトでは再シェーピングしない
- [Spatial Lens 設計](alchemy_zero_base_spatial_ui_lens_uix_architecture.md) §5 危険①の Tier 1（常駐アトラス）/ Tier 2（オンデマンド CJK・LRU）と整合する

### 9.1 段階

| 段階 | 内容 | 依存 |
|:---|:---|:---|
| T1 | advance・カーニング・日本語の禁則処理（行頭禁則 `、。）」` など / 行末禁則 `（「` など）・単語単位の簡易改行 | `ttf-parser`、MSDF 生成クレート（承認済み） |
| T2 | 完全なシェーピング（リガチャ・複雑な文字体系）。Bidi は T2 でも保証しない | [x00fe](slices/x00fe-ui-text-cjk-t2.md) **done**（`cosmic-text`+`etagere`・クライアント同梱 OFL） |

### 9.2 フォント

- 同梱の既定フォント: MSDF とラスタのアトラスをビルド時に生成して同梱する。ネットワークがなくても、ログイン前でも Dash が表示できる
- 差し替えの口: Theme の `font_family` トークンとフォントチェーン（指定フォント → 同梱既定 → CJK フォールバック）
- ユーザーが持ち込むフォントは [user_font_plan.md](user_font_plan.md)

### 9.3 テキスト入力

- フォーカスした 1 欄だけを編集バッファに昇格させる（Spatial Lens §5 危険③と同じ方式）
- Desktop は winit の `Ime` イベント（Preedit / Commit）を使う。変換中の文字列は下線付きで表示する
- 選択範囲とキャレットはコアの interaction 状態に持つ
- **VR のみ**: 公式仮想キーボードは Dash とは別の head-locked ボード（[x0101](slices/x0101-ui-official-virtual-keyboard.md)）。Desktop は OS/IME。OS IME 候補ブリッジは [x0102](slices/x0102-ui-xr-ime-candidate-bridge.md) **done**（Windows IMM）。ユーザー自作 KB は後続

```mermaid
flowchart LR
    Run["ShapedRun"] --> Sel{"画面上の px と文字種"}
    Sel -->|"大きい, VR, 見出し"| Msdf["MSDF アトラス"]
    Sel -->|"小さい, CJK"| Raster["ラスタアトラス: サイズ別"]
    Msdf --> Prim["glyph prim: atlas 種別を payload に持つ"]
    Raster --> Prim
```

---

## 10. 移植の進め方

**決定: F2 で旧レイアウト用のアダプタを作り、既存の Dash を新しい描画器に流す。CPU Canvas はその時点で廃止する。**

- **アダプタ**: 現行 `LayoutTree` の `DrawCmd`（Rect / Label / Icon）を PaintList に変換する薄い層。既存の Dash がそのまま角丸と滑らかな文字で表示される
- **描画経路**: F2 の時点で新しいものだけになる。旧 CPU Canvas（`gpu.rs` の `rasterize_cpu`、`ui_overlay.wgsl`、`upload_ui_canvas`）は F2 で削除する。新旧を同時に描く期間はない（x00f6 の禁止パターン 1 を避ける）
- **F4**: ページを 1 枚ずつ `view` 関数に書き直す。アダプタ経由のページと `view` のページは、どちらも PaintList を出すので混在してよい（描画経路は 1 本のまま）。Settings は [x00fb](slices/x00fb-ui-settings-view-f4.md) **F4.1 done**。Home / Exit は [x00fc](slices/x00fc-ui-home-exit-view-f4.md) **F4.2 done**。MainHub / Room / Inventory / Step1 は [x00fd](slices/x00fd-ui-mainhub-room-inventory-f4.md) **F4.3 done**。chrome / enter とアダプタ削除は [x00ff](slices/x00ff-ui-paint-adapter-removal-f4.md) **done**（`paint_adapter`→`paint`）。`context_radial` は [x0100](slices/x0100-ui-context-radial-view.md) で `view` 化 **done**
- Dash の chrome / enter まで `view` 化し、Dash 経路のアダプタ呼び出しを削除済み（モジュールは `paint`）。radial も Adapted 直構築（`adapt_layout_tree` はテスト用）
- **テスト**: ページごとの PaintList スナップショット（コアが決定的なので可能）と、「ヒット矩形 = 描画矩形」のテスト

```mermaid
flowchart LR
    Old["旧 LayoutTree のページ"] --> Adapter["F2: アダプタ"]
    New["view 関数のページ - F4 で 1 枚ずつ"] --> PL["PaintList"]
    Adapter --> PL
    PL --> Pipe["新しい描画器のみ"]
    Pipe --> Done["全ページ移行後にアダプタ削除"]
```

---

## 11. 性能予算

| 項目 | 予算 | 計測環境 |
|:---|:---|:---|
| dirty でないフレームの CPU コスト・アロケーション | ゼロ | Desktop・PC VR |
| 再レイアウト | 0.5ms 以下 | Desktop・PC VR（ネイティブ） |
| 再ペイント | 0.1ms 以下 | Desktop・PC VR（ネイティブ） |
| Dash の GPU 描画 | 片目あたり 0.5ms 以下 | Desktop・PC VR |
| 更新量 | hover・トゥイーンは数 KB 以下、構造変化は約 100KB（上限 384KB） | — |
| 1 パネルあたりの prim | 6000 個以下（超えたら debug assert とログ） | — |
| 同時トゥイーン | 1 パネルあたり 64 本以下 | — |
| ui-core の wasm 向け成果物サイズ | **≤ 2 MiB**（`libalchemy_ui_core.rlib` wasm32 release；cdylib は `forbid(unsafe_code)` と両立しないため rlib を記録） | CI |

Quest 級の GPU は目標値として扱い、ビルドができた時点で計測する。計測できない条件はスライスの完了条件にしない。

---

## 12. 保証の単位

| 単位 | 保証する | 保証しない |
|:---|:---|:---|
| ui-core | 同じ入力（状態・Theme・パネルサイズ・`now`）なら同じ PaintList と HitList を返す。GPU・時計・ファイル・スレッドに依存しない | 描画品質・フォントのラスタ結果 |
| ui-text | シェーピング結果とアトラスの UV を返す。どちらのアトラスを使うかを決める | UI の意味・レイアウト |
| ui-wgpu | PaintList を忠実に描く。dirty でないフレームでは転送しない | UI の意味 |
| Surface | ray または画面座標から panel UV への変換 | UI の意味 |

---

## 13. 設計段階と対応スライス

F0〜F5 は設計段階の名称。進捗はリンク先を参照し、新規スライスの ID は[ロードマップ管理ルール](README.md#管理ルール)に従う。

| 段階 | 内容 | DoD 要約 | 対応する U-R |
|:---|:---|:---|:---|
| **F0** | この正本と、切り出した 2 文書 | roadmap から参照される | U-R0 |
| **F1** | ui-core（Theme に `glass.rs` を吸収、UiBuilder、Interaction、トゥイーン表、`Resp<T>`、`TextShaper` トレイト） — [x00f7](slices/x00f7-ui-core-f1.md) | wasm ビルドが CI で通る・PaintList スナップショットテスト | — |
| **F2** | 共通のインスタンス描画（LOD0 / LOD2）、旧レイアウト用アダプタ、旧 CPU Canvas の削除、Spatial Lens の prim ループ廃止、dirty/partial upload — [x00f8](slices/x00f8-ui-instanced-f2.md) | 描画経路が 1 本・dirty でないフレームの GPU 転送ゼロ | U-R2・U-R3 |
| **F2.5** | `ui-text` の T1、同梱の既定フォント（MSDF とラスタ）、フォントチェーンの口 — [x00f9](slices/x00f9-ui-text-f2.5.md) | 5x7 ビットマップの廃止 | U-R3 |
| **F3** | Desktop の画面空間描画（画素一致）、`hit.rs` の共有、Desktop の IME の受け口 — [x00fa](slices/x00fa-ui-desktop-hit-f3.md) | Desktop と XR で入力契約が同じ | U-R1 |
| **F4** | ページを `view` に書き直す（Settings から）→ アダプタの削除。[F4.1](slices/x00fb-ui-settings-view-f4.md)・[F4.2](slices/x00fc-ui-home-exit-view-f4.md)・[F4.3](slices/x00fd-ui-mainhub-room-inventory-f4.md)・[アダプタ削除](slices/x00ff-ui-paint-adapter-removal-f4.md) | ヒット = 描画矩形のテスト・性能予算を満たす | U-R4 |
| **F5.1** | `extract.rs` → AdaptedLayout（[x0103](slices/x0103-ui-spatial-lens-view-f5.md)） | Spatial Lens も Dash と同型 view/pack | U-R5 前半 |
| **F5.2** | LOD1、ワールド内パネル仕上げ — [x0104](slices/x0104-ui-lod1-bake-f5.md) | 中距離ベイク 1 quad | U-R5 後半 |

別計画: [user_font_plan.md](user_font_plan.md)、[web_surface_plan.md](web_surface_plan.md)、T2（`rustybuzz`・XR 仮想キーボード、人の承認が必要）。

---

## 14. 設計評価の記録（2026-11-29）

この設計は 2 回の評価を経て、次の指摘を反映済み。

| 指摘 | 反映先 |
|:---|:---|
| パネルをベイクすると MSDF の利点が消える | §3（直接描画・ベイクは LOD1 のみ） |
| `WidgetId` とページ API が層間ルールに反する | §4 |
| モーションの設計がない | §5.4・§6 |
| 固定 960x540 ではレスポンシブにならない | §7 |
| Spatial Lens との統合が遅い | §8 |
| 文字組み・テキスト入力 | §9 |
| 一括移植のリスク | §10 |
| フォント派生アセットの信頼性 | [user_font_plan.md](user_font_plan.md) |
| パネル内の depth write で Z ファイティング | §3.1 |
| 1 DrawCall と Z ソートの矛盾 | §3.1 |
| 小さい文字と CJK は MSDF でにじむ | §9 |
| Radix の段階と状態レイヤーの二重定義 | §5.1 |
| Web 固有の仕組みを先に決めすぎ | [web_surface_plan.md](web_surface_plan.md) |
| ユーザーフォントは土台の範囲外 | [user_font_plan.md](user_font_plan.md) |
| Dash に LOD1 は不要 | §3.2 |
| 更新量の見積もり・Quest の計測不能 | §3.3・§11 |

---

← [単一空間板計画](dash_single_board_plan.md) · [feel 正本](feel_edit_experience.md) · [目次](README.md)
