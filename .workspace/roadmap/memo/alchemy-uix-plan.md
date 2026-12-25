# Alchemy メモ — Alchemy UIX コンポーネント強化＆Context Radial 再構築：設計・実施計画書

* **種別**: `memo/` 設計＆実装分割（正本は各 [`../slices/world-editing/s-*`](../slices/world-editing/)）
* **日付**: 2026-12-20
* **親本線**: [`../alchemy_zero_base_spatial_ui_lens_uix_architecture.md`](../alchemy_zero_base_spatial_ui_lens_uix_architecture.md) · [`../feel_edit_experience.md`](../feel_edit_experience.md) · [`resonite-like-slot-hierarchy-plan.md`](resonite-like-slot-hierarchy-plan.md)
* **参考**: [Resonite Components:UIX](https://wiki.resonite.com/Category:Components:UIX)

---

## 1. 背景と目的

Alchemy には既に World UI Phase 1（`UiCanvas` / `UiRect` / `UiLayout` / `UiImage` / `UiText` / `UiButton` と `client/app/src/world_ui`）が存在する。一方で、

1. コンポーネント構成が Phase 1 の最小 6 種に留まり、レイアウト制御（`HorizontalLayout` / `VerticalLayout` / `LayoutElement` / `ArcLayout`）、クリッピング（`Mask`）、インタラクション（`Checkbox` / `Slider` / `ScrollRect`）、扇形描画（`OutlinedArc`）が不足している。
2. 現行 `world_ui` はフレームごとの `HashSet` / `Vec` 確保やルーム全体の `scene_sig` による全 Canvas 再ベイクを行っており、大量の UI パネルを並べたときの CPU / GPU 効率に改善余地がある。
3. `context_radial`（ラジアルメニュー）と `system_ui`（Dash）がそれぞれ独自の手書き `AdaptedLayout` で構築されており、ワールド上の UI コンポーネント基盤と二重保守になっている。

本計画では **Resonite UIX のカテゴリ・命名・構成力** を参考にしつつ、実行基盤は Resonite ではなく **Alchemy 固有の土台** に最適化した UIX コア基盤（Wave 1〜4）と、その最初の応用としての **Context Radial 再構築（Wave 5）** を段階的に着陸させる。Dash 全画面の再構築は後続フェーズ（Phase B）へ分離し、本計画で共通土台（ローカル UIX ストア・`Mask`・`ScrollRect`・`LayoutElement`・`Slider`・`Checkbox`）を整える。

---

## 2. 第一原理：Resonite の土台 vs Alchemy の土台

Resonite（FrooxEngine + Unity 動的メッシュ + ProtoFlux）と Alchemy（Ring 1 `SceneStore` + Ring 2 `EpochSheet` + `SpatialLensGpu` 64B `GpuUiPrim` インスタンス描画 + Dual-AST `Logic`）は土台が根本的に異なる。Alchemy では以下の原則を固定する。

### 2.1 GPU 効率（CPU メッシュ再構築ゼロ・1 Canvas = 1 DrawCall）

- **64B `GpuUiPrim` インスタンス描画**: すべての UI 要素を既存の `SpatialLensGpu`（1 prim = 64B・1 Canvas = 1 `GpuPanelHeader` = 1 DrawCall）へパックする。CPU で頂点メッシュを再構築しない。
- **`Mask` は 0-DrawCall クリップ**: ステンシルバッファによる DrawCall 分割は行わず、既存の `GpuUiPrim.clip_rect` の矩形交差伝播（`instanced_prim.wgsl` の soft-clip）で実現する。
- **`OutlinedArc` は SDF シェーダ拡張**: ラジアルの扇形リングをポリゴン分割せず、`UiPrimKind::OutlinedArc = 6` として 64B `GpuUiPrim` + WGSL SDF で 1 セクター = 1 Quad 描画する（解像度非依存・アンチエイリアス付き）。
- **部分 GPU 転送**: 既存の `SpatialLensGpu::upload`（`PrimUploadPlan::Partial`）を活かし、Hover 色変化など局所変更時は該当 1 prim（64B）のみ DMA 転送する。

### 2.2 CPU 効率（SoA・Dirty 2 段階分離・距離 LOD）

- **1 Canvas = 1 3D OBB**: 3D 空間でレイ交差する対象は `Canvas` ルートの OBB 1 枚のみ。子孫 UI ノードは 3D コライダーや LBVH エントリを増やさない。内部要素のヒットは Canvas 2D UV 上の SoA 配列で解決する。
- **フレーム間ゼロアロケーション**: DFS 訪問管理・子リスト・レイアウト矩形・ヒット配列を SoA スクラッチバッファで事前確保・再利用する。
- **Canvas 単位の Dirty 2 段階分離**:
  - **Layout Dirty**: 当該 Canvas サブツリーの構造・`RectTransform`・Layout 系フィールドが変わったときのみ 2-pass レイアウト（計測 → 配置）を実行する。
  - **Visual / Hover Dirty**: Hover・Press・色・値変化のみならレイアウトを再計算せず、キャッシュ済み矩形から該当 `GpuUiPrim` だけを再パックする。
- **3 段階距離 LOD**: `SpatialLensGpu` 既存の LOD0（近距離フル描画）/ LOD1（中距離オフスクリーンベイク再利用）/ LOD2（遠距離ガラス板 1 Quad）を `Canvas` へ接続する。

### 2.3 ネットワーク効率（共有 World UI vs 個人 Local UI の分離）

| 実行モード | データストア | ネットワーク同期 | 用途 |
|:---|:---|:---|:---|
| **共有 World UI** | ルーム `SceneStore`（CRDT / Zenoh） | 構造と確定値のみ署名付き `EditSetField` | ワールド内の操作盤・看板・ギミック UI |
| **個人 Local UI** | ローカル専用 `SceneStore`（インメモリ） | **0 Byte（ネットワーク同期なし・ローカル完結）** | Context Radial・将来の Dash（ログイン前／切断中も動作、個人情報非露出） |

- **共有 World UI の揮発プレビュー＆確定 1 Commit**:
  - Hover / Press ハイライト、`ScrollRect` のスクロール位置（既定ローカル）、`Slider` ドラッグ途中の表示はローカルで 60/120Hz 即時反映し、**リリース確定時にのみ署名付き `EditSetField` を 1 回 Commit** する（帯域と SoftLease/CAS 競合を最小化）。
- **共通エンジン**: 共有 World UI も個人 Local UI も **同一の `UixEngine`（`client/app/src/world_ui`）** でレイアウト・ベイク・ヒット判定する。

### 2.4 リアクティブ結線と Phase 1 置き換え方針

- **Dual-AST `Logic` 連動**: ワールド UI の `Button`（`Pulse`）・`Checkbox`（`Checked`）・`Slider`（`Value`）は、サンドボックス化された Dual-AST `Logic`（`SOURCE_COMPONENT` / `TARGET_COMPONENT`）から直接参照可能にする。任意スクリプト実行（ProtoFlux 相当）は入れない。
- **Phase 1 置き換え（命名統一優先）**: 既存の `UiCanvas` / `UiRect` / `UiLayout` / `UiImage` / `UiText` / `UiButton`（discriminant `11..=16`）は互換維持より Resonite 準拠の命名統一を優先して Wave 1 で置き換える（Elixir サーバー側にはハードコード参照がないため Rust ワークスペース内で完結できる）。

---

## 3. アーキテクチャ全体像

```mermaid
flowchart TB
  subgraph stores [UI Data Sources]
    WorldStore["Room SceneStore (CRDT Synced)"]
    LocalStore["Local SceneStore (0-Byte Network)"]
  end

  subgraph engine [Shared UixEngine in client/app/src/world_ui]
    DirtyGate["Per-Canvas Dirty Gate (Layout vs Visual)"]
    SoALayout["SoA 2-Pass Layout Solver (RectTransform / V-H / Arc)"]
    PrimBaker["64B GpuUiPrim Baker (RoundedBox / Text / OutlinedArc)"]
    Hit2D["2-Stage Hit Test (OBB Ray -> 2D Rect & Polar Arc)"]
  end

  subgraph gpu [SpatialLensGpu Pipeline]
    PartialUpload["Partial Prim Upload (64B Diff Runs)"]
    InstancedDraw["1 Canvas = 1 DrawCall + Distance LOD0/1/2"]
  end

  subgraph outputs [Interaction Outputs]
    WorldCommit["Signed EditSetField Commit (Dual-AST Logic)"]
    LocalEvent["Local Callback Dispatch (Context Radial / Future Dash)"]
  end

  WorldStore --> DirtyGate
  LocalStore --> DirtyGate
  DirtyGate --> SoALayout --> PrimBaker --> PartialUpload --> InstancedDraw
  SoALayout --> Hit2D
  Hit2D -->|"World Canvas (On Release / Commit)"| WorldCommit
  Hit2D -->|"Local Canvas (Zero Latency)"| LocalEvent
```

---

## 4. Resonite UIX 全体体系とのマッピング

Resonite UIX の主要カテゴリを、本計画（Wave 1〜5）・後続フェーズ（Phase B / C）・Alchemy 土台による不要／代替に仕分ける。

| カテゴリ | Resonite UIX コンポーネント | Alchemy での扱い | 配置フェーズ |
|:---|:---|:---|:---|
| Root | `Canvas` | 1 Canvas = 1 OBB + 1 DrawCall（Phase 1 `UiCanvas` 置換） | **Wave 1** |
| Root | `RectTransform` | Anchors + Offsets（Phase 1 `UiRect` 置換） | **Wave 1** |
| Root | `NestedCanvas` | サブ階層独立 Canvas / Z 制御 | Phase C |
| Graphics | `Image` | RoundedBox SDF（fill / border / radius、Phase 1 `UiImage` 置換） | **Wave 1** |
| Graphics | `Text` | Tier-1 MSDF + Tier-2 CJK 動的アトラス（Phase 1 `UiText` 置換） | **Wave 1** |
| Graphics | `Mask` | `clip_rect` 交差伝播による 0-DrawCall クリップ | **Wave 1–2** |
| Graphics | `OutlinedArc` | `UiPrimKind::OutlinedArc` SDF（1 セクター = 1 Quad） | **Wave 4** |
| Graphics | `RawImage` / `TiledRawImage` | `alch://` `StaticTexture2D` 導入後のテクスチャ描画 | Phase C |
| Graphics | `DualColorImage` / `GradientImage` / `RawGraphic` | シェーダ拡張（必要時） | Phase C |
| Graphics | `RectMesh` | **不要**（Alchemy は CPU メッシュ再構築を行わない） | 代替済 |
| Layout | `VerticalLayout` / `HorizontalLayout` | 2-pass スタック（Phase 1 `UiLayout` を分離置換） | **Wave 1–2** |
| Layout | `LayoutElement`（+ `IgnoreLayout` フラグ） | Min / Preferred / Flexible Size + レイアウト除外 | **Wave 1–2** |
| Layout | `ArcLayout`（`ArcSegmentLayout` 統合） | 極座標セクター配置（子 `OutlinedArc` / ラベル連動） | **Wave 4** |
| Layout | `GridLayout` / `ContentSizeFitter` / `AspectRatioFitter` / `FixedRectFitterLayout` | Dash・一覧レイアウト向け拡張 | Phase B |
| Layout | `GraphicChunkRoot` | **不要**（`SpatialLensGpu` インスタンス描画＋部分転送で代替） | 代替済 |
| Interaction | `Button` | Hover/Press + `Pulse`（Phase 1 `UiButton` 置換） | **Wave 1** |
| Interaction | `Checkbox` | `Checked (bool)` トグル + Dual-AST 連動 | **Wave 3** |
| Interaction | `Slider`（`Slider<T>` の最小 `f32` 版） | ドラッグ中ローカルプレビュー + リリース 1 Commit | **Wave 3** |
| Interaction | `ScrollRect` | `Mask` 連動 2D スクロール（既定ローカル状態） | **Wave 3** |
| Interaction | `InteractionBlock`（+ `HoverArea` 相当） | レイ貫通制御・カーソル文脈連携 | **Wave 3** |
| Interaction | `TextField` / `ProgressBar` / `ModalOverlay` / `ModalOverlayManager` / `RadiantModalOverlay` | Dash 再構築向け（IME / 仮想キーボード / モーダル） | Phase B |
| Interaction | `Expander` / `ValueRadio` / `ReferenceRadio` / `UIGrabInstancer` | 高度インタラクション | Phase C |
| Interaction | `AssetReceiver` / `ReferenceReceiver` / `ValueReceiver` / `*ProxySource` / `HoverDynamicValueSet` | **Alchemy 方式で代替**（Dual-AST `Logic` + Inspector Picker / ローカルコールバック） | 代替済 |
| Utility | `SlideSwapRegion` / `AxisMultiViewportPanner` | Dash ページ切替・タブ遷移向け | Phase B |
| Utility | `RectSizeDriver` / `RectSlotDriver` / `ProjectedRectSlotDriver` / `RectTransformLerp` | 必要時に Dual-AST / ランタイムドライバとして拡張 | Phase C |

---

## 5. コンポーネント Discriminant・`edit_field_id` 割り当て（Wave 1〜4）

`protocol/src/edit_field_ids.rs` の `k * 100 ..= k * 100 + 99` 規約に従う。

| `ComponentKind` | Discriminant | `category_path` | `edit_field_id` 帯 | 導入 Wave |
|:---|---:|:---|:---|:---|
| `Canvas`（旧 `UiCanvas`） | `11` | `&["UI"]` | `1100..=1199` | Wave 1 |
| `RectTransform`（旧 `UiRect`） | `12` | `&["UI"]` | `1200..=1299` | Wave 1 |
| `VerticalLayout`（旧 `UiLayout`） | `13` | `&["UI", "Layout"]` | `1300..=1399` | Wave 1 |
| `Image`（旧 `UiImage`） | `14` | `&["UI", "Graphics"]` | `1400..=1499` | Wave 1 |
| `Text`（旧 `UiText`） | `15` | `&["UI", "Graphics"]` | `1500..=1599` | Wave 1 |
| `Button`（旧 `UiButton`） | `16` | `&["UI", "Interaction"]` | `1600..=1699` | Wave 1 |
| `HorizontalLayout` | `20` | `&["UI", "Layout"]` | `2000..=2099` | Wave 1 |
| `LayoutElement` | `21` | `&["UI", "Layout"]` | `2100..=2199` | Wave 1 |
| `Mask` | `22` | `&["UI", "Graphics"]` | `2200..=2299` | Wave 1 |
| `Checkbox` | `23` | `&["UI", "Interaction"]` | `2300..=2399` | Wave 3 |
| `Slider` | `24` | `&["UI", "Interaction"]` | `2400..=2499` | Wave 3 |
| `ScrollRect` | `25` | `&["UI", "Interaction"]` | `2500..=2599` | Wave 3 |
| `InteractionBlock` | `26` | `&["UI", "Interaction"]` | `2600..=2699` | Wave 3 |
| `OutlinedArc` | `27` | `&["UI", "Graphics"]` | `2700..=2799` | Wave 4 |
| `ArcLayout` | `28` | `&["UI", "Layout"]` | `2800..=2899` | Wave 4 |

> **注記（discriminant の欠番）**: `17`〜`19` は既存の `RigidBody`（s-787）・`QuadMesh`（s-812）・`StaticMesh`（s-814）が使用中のため、UIX 追加分は `20` から開始する（`17`〜`19` は欠番ではなく既存 Kind の予約済み範囲）。`1300`（旧 `UI_LAYOUT_DIRECTION`）は `HorizontalLayout` 分離に伴い廃止し、wire 互換は保証しない（詳細は [s-866](../slices/world-editing/s-866-uix-core-naming-and-layout-specs.md)）。

---

## 6. 依存関係と Wave 構成（1 PR ≈ 1 スライス）

```mermaid
flowchart TB
  W1["s-866 #866<br/>Wave 1: UIX命名統一とコア仕様再編"]
  W2["s-867 #867<br/>Wave 2: SoA UIXエンジン + Dirty分離 + LOD"]
  W3["s-868 #868<br/>Wave 3: Checkbox / Slider / ScrollRect + 揮発プレビュー"]
  W4["s-869 #869<br/>Wave 4: OutlinedArc SDF + ArcLayout + 極座標ヒット"]
  W5["s-870 #870<br/>Wave 5: Context Radial のローカル UIX 再構築 + architecture更新"]
  W1 --> W2
  W2 --> W3
  W2 --> W4
  W4 --> W5
  W3 -->|"共通入力・Stickiness統合（実依存）"| W5
```

### 発行済みスライス一覧（1 PR ≈ 1 スライス）

| 波 | スライス | Issue | 目的 | 主変更境界 | 依存 |
|:---|:---|:---|:---|:---|:---|
| **Wave 1** | [s-866](../slices/world-editing/s-866-uix-core-naming-and-layout-specs.md) | [#866](https://github.com/FRICK-ELDY/alchemy/issues/866) | UIX 命名統一・`HorizontalLayout`/`LayoutElement`/`Mask` 登録・`F32x4` 整備 | `protocol` / `shared-sim` / `dual_ast` | — |
| **Wave 2** | [s-867](../slices/world-editing/s-867-uix-soa-engine-dirty-split-lod.md) | [#867](https://github.com/FRICK-ELDY/alchemy/issues/867) | SoA ゼロアロケーション `UixEngine`・Canvas 単位 Dirty 分離・距離 LOD | `client/app/src/world_ui` / `surface` | s-866 |
| **Wave 3** | [s-868](../slices/world-editing/s-868-uix-interactions-volatile-preview.md) | [#868](https://github.com/FRICK-ELDY/alchemy/issues/868) | `Checkbox`/`Slider`/`ScrollRect`/`InteractionBlock` + ローカル揮発プレビュー | `protocol` / `shared-sim` / `world_ui` | s-867 |
| **Wave 4** | [s-869](../slices/world-editing/s-869-uix-outlined-arc-and-arc-layout.md) | [#869](https://github.com/FRICK-ELDY/alchemy/issues/869) | `OutlinedArc` SDF シェーダ・`ArcLayout`・極座標ヒット判定 | `spatial_lens/shaders` / `shared-sim` / `world_ui` | s-867 |
| **Wave 5** | [s-870](../slices/world-editing/s-870-context-radial-local-uix-rebuild.md) | [#870](https://github.com/FRICK-ELDY/alchemy/issues/870) | Context Radial のローカル UIX 再構築＆`architecture/current` 更新 | `context_radial` / `surface` / `architecture` | s-868, s-869 |

PR 時は [`pr-workflow.mdc`](../../../.cursor/rules/pr-workflow.mdc) / [`ship-feature`](../../../.cursor/skills/ship-feature/SKILL.md) に従う。進捗は各スライスの `status` のみ更新する。

---

## 7. 非保証（本計画全体）

- Dash（`system_ui`）全画面の再構築（後続 Phase B へ分離）
- `TextField` / OS IME / 仮想キーボード統合・`GridLayout` / `ContentSizeFitter` / `ModalOverlay`（Phase B）
- `NestedCanvas` / `RawImage`（`StaticTexture2D`）/ `GradientImage` / `DualColorImage` / `Expander`（Phase C）
- ProtoFlux 等の任意ユーザーコード実行・ジェネリック型 `<T>` の動的登録
- 新規外部レイアウトクレート（`taffy` 等）の無断追加（必要な場合は Guardrails に従い人へ回す）
- 認証・認可・署名検証・SoftLease・検疫・ライセンス境界の緩和

---

## 8. Phase B — `system_ui`（`AdaptedLayout`）→ UIX 移行順と引退条件

Context Radial（Wave 5 / [s-870](../slices/world-editing/s-870-context-radial-local-uix-rebuild.md)）の UIX 化完了後、`client/app/src/system_ui/`（手書き `AdaptedLayout`）と `client/app/src/world_ui/`（UIX `UixEngine`）の並走を常態化させないため、Phase B の移行順・引退条件・目標レビュー期日をここに固定する（s-947）。

### 8.1 移行順

| 段階 | 内容 | 主変更境界 |
|:---|:---|:---|
| **Step 1: Phase B コンポーネント整備**（**s-1119 完了**） | `TextField`（OS IME・仮想キーボード・パスワードマスク・制御文字サニタイズ連携）、`ModalOverlay`（最前面描画＋背後貫通遮断）、`GridLayout` / `ContentSizeFitter` をローカル UIX へ追加 | `protocol` · `shared-sim/scene_store` · `world_ui` · `surface/{desktop,xr}` |
| **Step 2: Dash ページ群の段階移植**（先行 3 タブ **s-1119 完了**、残り全画面 **s-1120 完了**） | 軽量タブ（`settings` / `exit` / `room`・**s-1119 完了**）に加え、一覧・認証タブ（`worlds` / `inventory` / `home`）・`chrome`・`popup`・オンボーディング・確認／通報／入室モーダルをすべて `DashLayer` + `DashUixPages`（ローカル `SceneStore` + `UixEngine`）へ置換完了（`UiAction` 契約維持） | `system_ui/dash/` · `world_ui` |
| **Step 3: `AdaptedLayout` 廃止**（Dash 側 **s-1120 完了**） | `system_ui/dash/`・`system_ui/dash_panel/` から `AdaptedLayout` / `AdaptedViewBuilder` / `PageViewBuilder` および旧 `ui_bridge.rs` を完全削除し、Dash 描画・ヒットテスト・IME 矩形解決を UIX へ一本化（`retires: [system_ui/AdaptedLayout]`）。Dash 外ツール・非 Dash オーバーレイが依存する最小プリミティブのみ `system_ui/paint/`（`board_pack.rs` 等）へ隔離残置 | `system_ui/` · `surface/{desktop,xr}` · `architecture/current/10_client_app.md` |

### 8.2 `AdaptedLayout` 引退条件（s-1120 達成済み）

1. Dash 全タブ・Chrome・オンボーディング・入室／通報モーダルがローカル UIX（`SceneStore` + `UixEngine`）で動作している（**達成**）
2. Desktop / OpenXR 両サーフェスで OS IME・仮想キーボード・秘密欄保護・音声／通報 UI・接続切替／ログアウト時リセットを含む全ユニットテストが UIX 実装上で全緑（**達成**）
3. `client/app/src/system_ui/{dash/,dash_panel/}` からの `AdaptedLayout` / `AdaptedViewBuilder` / `PageViewBuilder` 参照がゼロ、Dash 専用旧ビルダー・`ui_bridge.rs` 削除済み（**達成**；非 Dash ツール向け `paint/` プリミティブは隔離残置）
4. `UiAction` の責務分離（`system_ui` は HTTP / Zenoh / host spawn を持たない）が維持されている（**達成**）

### 8.3 目標レビュー期日

- **2027-06-30**: Phase B 完了済み（`s-1119`・`s-1120`）。残置した非 Dash ツール向け `system_ui/paint/` プリミティブの段階的 UIX 移行可否をレビューする

---

← [`README.md`](../README.md) · [Spatial UI アーキテクチャ](../alchemy_zero_base_spatial_ui_lens_uix_architecture.md)
