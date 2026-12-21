# Alchemy — 体感・編集体験本線（Feel / Edit）

* **種別**: **体験本線**の優先度・段階正本（品質本線枠クローズ後の「配線・操作感・公式 UI・拡張土台」）
* **前提**: 品質本線 [scene_store_sim_arena.md](scene_store_sim_arena.md) Phase 1–3 枠は [x00e9](slices/x00e9-rigid-solver-boundary.md) で **done / クローズ**（器はある。体感経路の多くは未配線）
* **規模本線**: [spatial_interest.md](spatial_interest.md)（本ファイルと混同しない）
* **UI 第一原理**: [alchemy_zero_base_spatial_ui_lens_uix_architecture.md](alchemy_zero_base_spatial_ui_lens_uix_architecture.md)（Spatial Lens / Uber-SDF / Zero-String / CustomUIX）
* **拡張ギャップ（ヒッチ・IME）**: [memo/alchemy-expansion.md](memo/alchemy-expansion.md)（**E1 / E2** — 本線番号と非共有）
* **アバター見た目・ダンス**: [memo/avatar-animation-ux.md](memo/avatar-animation-ux.md)（本線番号と非共有）
* **既存 Facet 最小**: [slices/x000f-dash-facet-minimal.md](slices/x000f-dash-facet-minimal.md)（公式語彙のみ。**Fc 拡張は deferred** — §4.5）
* **新規スライス**: [ロードマップ管理ルール](README.md#管理ルール)に従い、GitHub Issue 番号を ID に使う。以下の F / L / T / G などは計画内の区分であり、スライス ID とは別。
* **Dash 差し替え正本**: [dash_single_board_plan.md](dash_single_board_plan.md)（x00f6 Dual 撤回後の単一空間板）

### 番号規約

品質本線 Phase 1a–3・規模本線・improvement P0〜・Expansion **E1/E2** と **番号を共有しない**。本正本は次の帯のみ使う。

| 帯 | 意味 |
|:---|:---|
| **F** | Feel wiring — Scene Store / Sim Arena 契約を Ring3・操作まで通す |
| **L** | Laser — Resonite 流インタラクションレーザー |
| **T** | Text — Zero-String / MSDF / CJK / 文言カタログ |
| **G** | Glass — 公式ダッシュの本番見た目（安価ガラス） |
| **Fc** | Facet — ダッシュにモジュールを足せる土台（**枠のみ・本線着手外 / deferred** · §4.5） |
| **U** | UIX — 公式 UI 経路＋将来 CustomUIX（ユーザー拡張は信頼境界が要る） |
| **E** | Expansion — [memo/alchemy-expansion.md](memo/alchemy-expansion.md) のまま（ヒッチ根絶・IME・CAS GC） |

---

## 1. 目的と非目的

### 目的

1. 品質本線で置いた **器（Scene Store / Sim Arena / SoftLease / PendingLocalOps / AvatarRig 境界 / RigidSolver 境界）を、遊べる・編める経路まで配線**する。
2. VR レーザー・**公式固定ダッシュ**の見た目・文字を、**Resonite 相当の体験目標**として段階化する（クローン実装はしない。Facet ユーザー装着は **当面しない / deferred** — §4.5）。
3. 「やることが多すぎる」状態を、**1 体感バグ＝1 スライス**の着手順に落とす。

### 非目的（本正本では扱わない / 他へ委譲）

| 対象 | 委譲先 |
|:---|:---|
| Scene Store CRDT / Carry-Over 契約そのもの | [scene_store_sim_arena.md](scene_store_sim_arena.md) |
| CCU / cell interest | [spatial_interest.md](spatial_interest.md) |
| Drive Git / clone·fetch / VCS UI | [assets-vcs-draft.md](../0_doc/architecture/assets-vcs-draft.md) |
| social revoke / kick deny / cell 回復 | [improvement-plan-2026-11-18.md](../0_doc/evaluation/improvement-plan-2026-11-18.md) |
| rapier3d / AVBD 再導入 | 人承認・別決（guardrails） |
| Proprietary 検疫閾値 | OSS に置かない（licence-and-boundaries） |
| Dual-AST Kernel / ProtoFlux 本丸 | overview 目標・本線外 |
| **Facet 拡張**（ユーザー装着・並べ替え・Spawn・Anchors 等） | **枠は §4.5（deferred）**。再開条件は同節。スライス未発行 |

---

## 2. 現状ギャップ（器 done vs 体験）

| 領域 | 状態 | 体験への意味 |
|:---|:---|:---|
| Scene Store / Sim Arena / SoftLease / PendingLocalOps | **done**（Grab 配線は [x00f1](slices/x00f1-pending-local-ops-wire.md)） | 共同編集・楽観予測の器＋Grab ミラー |
| TELEPORT → GPU snap | **done**（[x00eb](slices/x00eb-teleport-gpu-snap.md)） | 生成・Reparent の残像・ちぎれを Curr へ即スナップ |
| Depth Bucket / bitmask edge | **done**（[x00ef](slices/x00ef-depth-bucket-hierarchy.md) / [x00f0](slices/x00f0-bitmask-edge-observer.md)） | 親子追従・Enabled ON 初速リセット |
| AvatarRig / RigidSolver | 境界 **done**・host tick **未配線** | 揺れもの・剛体が画面に出ない |
| Inspector（x00bc / [x00f2](slices/x00f2-inspector-setfield-commit.md) / [x00f3](slices/x00f3-soft-lease-visibility.md) / [x00f4](slices/x00f4-drag-volatile-commit.md) / [x012a](slices/x012a-inspector-net-volatile-scrub.md)） | Desktop POS 2D スクラブ → ネット揮発 + 多軸 1 Commit；SoftLease chrome | XR スクラブ・Presence 名は非保証 |
| XR レーザー | **L0+L1+L2+L3 done**（Primary＋Settings＋XR smooth＋ベジェ＋Stickiness/Press-Lock＋Cursor 倍率＋ShowInDesktop；[s-554](slices/world-editing/s-554-xr-laser-bezier-and-tip-grab.md) / [#556](https://github.com/FRICK-ELDY/alchemy/issues/556)） | Haptics 振動・ダブルクリック・他者常時同期は非保証 |
| `InteractionLaserConfig` | Settings 露出＋`laser.json` 永続（[x00ee](slices/x00ee-laser-settings-l1.md)）＋ShowInDesktop 3D ビーム描画（[#556](https://github.com/FRICK-ELDY/alchemy/issues/556)） | Desktop Dash 開時は 2D 画面空間のため非描画 |
| Dash | 共通インスタンス板（[x00f8](slices/x00f8-ui-instanced-f2.md)）＋ Desktop 画面空間（[x00fa](slices/x00fa-ui-desktop-hit-f3.md)）＋ 全本文＋chrome/enter `view`（[x00fb](slices/x00fb-ui-settings-view-f4.md)–[x00ff](slices/x00ff-ui-paint-adapter-removal-f4.md)）＋ radial `view`（[x0100](slices/x0100-ui-context-radial-view.md)）＋ VR 公式 KB（[x0101](slices/x0101-ui-official-virtual-keyboard.md)）＋ XR IME 候補（[x0102](slices/x0102-ui-xr-ime-candidate-bridge.md)）＋ Lens AdaptedLayout（[x0103](slices/x0103-ui-spatial-lens-view-f5.md) **done**）＋ LOD1 bake（[x0104](slices/x0104-ui-lod1-bake-f5.md) **done**） | foundation F5 done |
| Facet | 公式 `FacetId` / Pinned Exit のみ（[x000f](slices/x000f-dash-facet-minimal.md)） | **Fc 拡張は deferred**（§4.5）。グリッド装着・ユーザー追加は当面やらない |
| 文字 | DirectNumber ＋ [x00f9](slices/x00f9-ui-text-f2.5.md) T1 ＋ [x00fe](slices/x00fe-ui-text-cjk-t2.md) Tier2 CJK（クライアント同梱）＋ VR 公式 KB（[x0101](slices/x0101-ui-official-virtual-keyboard.md)）＋ XR IME 候補ブリッジ（[x0102](slices/x0102-ui-xr-ime-candidate-bridge.md)） | 文言カタログ |

**原則:** 新アルゴリズムより、**既存契約を Ring2→Ring3 / UI まで通す**。Phase 飛び越し禁止の精神は維持（品質本線の契約を壊さない）。

---

## 3. 推奨着手順（要約）

```text
L0  Primary レーザー表示ゲート（独立・即効）
F0  TELEPORT GPU → Depth Bucket → bitmask edge → PendingLocalOps 実操作接続
G0  軽量ガラス語彙（シェル＋Card/Control・ブラーなし）＋板経路布石
T1  Static MSDF（ASCII / 数字 / アイコン）
L1  Settings ↔ InteractionLaserConfig（Resonite LaserSettings 写像）
F1  Inspector Commit / SoftLease 見える化 / ドラッグ揮発↔Commit
L2  XR ビームへ角度変調スムージング本配線
U0  XR 板＋CPU 重ね Dual ← **reverted**（[x00f6](slices/x00f6-dash-plate-u0.md)）
U-R* 単一空間板差し替えの旧段階名（Dash UI 土台の F0〜F5 に置換）
T2   CJK＋IME（人承認）— 板計画と並走可
U1  公式 UI データ駆動（単一経路のあと）
F2  AvatarRig host 配線 / アバター見た目 A / 剛体は別決
U2  CustomUIX（ユーザー中身 — 信頼境界が要る・後段）
G1  アクティブ板だけの任意 blur（実測後）
E1  ヒッチ根絶（スキニング / Async PSO / LOD builder）
───
Fc0–Fc6  枠のみ・deferred（§4.5）。本線フローに入れない
```

**次の着手候補**は[関連スライスと後続候補](#関連スライスと後続候補)を参照。**Fc 拡張は deferred**（枠は §4.5）。

---

## 4. Wave 詳細

### 4.1 F — Feel wiring（編集体験の物理的正しさ）

| ID | 内容 | なぜ先か | 根拠・注意 |
|:---|:---|:---|:---|
| **F0-1** | **TELEPORT → GPU snap**（[x00eb](slices/x00eb-teleport-gpu-snap.md) **done**） | SetParent・ワープの残像が編集を壊す | Arena → sheet `FLAG_TELEPORT` → Epoch lerp/WGSL スナップ。**新規生成**は pack ABA。ワイヤ Frame bit / PendingLocalOps 自動供給は非保証 |
| **F0-2** | **Depth Bucket 階層伝播**（[x00ef](slices/x00ef-depth-bucket-hierarchy.md) **done**） | 親子編集のワールド座標 | host Step 3：**depth 順一巡**（祖先確定→dirty invert→compose）。子も Grab/動力学可。伝播は pos/scale のみ。Reparent 契約 A |
| **F0-3** | **bitmask edge Observer**（[x00f0](slices/x00f0-bitmask-edge-observer.md) **done**） | Enabled ON 初速リセット等 | Step 1。物理掴み SSoT は `holder_slot`（SoftLease と二重化しない） |
| **F0-4** | **PendingLocalOps を実操作へ**（[x00f1](slices/x00f1-pending-local-ops-wire.md) **done**） | x00e6 は器。Grab 経路へ接続 | Published 非汚染を崩さない。Inspector Commit は → F1 |
| **F1-1** | Inspector スクラブ → SetField Commit（[x00f2](slices/x00f2-inspector-setfield-commit.md) **done**） | x00bc が明示的に保証していない穴 | SoftLease ゲート流用。Save pose 永続は非保証 |
| **F1-2** | SoftLease の見える化（[x00f3](slices/x00f3-soft-lease-visibility.md) **done**） | 編集ロックの「誰が握っているか」 | 物理 Grab と別概念。Commit `lease_holder_actor_id` → Lens `LK` chrome |
| **F1-3** | ドラッグ揮発 ↔ Commit 1 回（[x00f4](slices/x00f4-drag-volatile-commit.md) **done**） | 密座標を CRDT に載せない契約の UI 側 | 多軸 1 proposal。ネット揮発 → [x012a](slices/x012a-inspector-net-volatile-scrub.md)。**非保証→後続:** Grab 離し姿勢 Commit |
| **F2-1** | AvatarRig → host tick 配線 | XPBD が画面に出る | Slot 爆発禁止 |
| **F2-2** | アバター見た目 A（root 静的 GLB） | ボックス→人型 | [avatar-animation-ux.md](memo/avatar-animation-ux.md) 段 A |
| **F2-3** | 剛体ソルバ本体 | **人承認・別決**。当面既存 XPBD 接触可 | rapier/AVBD 未採択 |

**F1-3 後続**

| 候補 | 内容 | 注意 |
|:---|:---|:---|
| Inspector ネット揮発スクラブ（[x012a](slices/x012a-inspector-net-volatile-scrub.md) **done**） | ドラッグ中 `…/scrub` → host Frame 一時 overlay（他者可視）。離しは従来どおり CRDT/`…/edit` 1 回 | CRDT には載せない。SoftLease/Grab SSoT 非破壊 |
| Grab 離し姿勢の構造 Commit（[s-565](slices/world-editing/s-565-grab-release-commit-acked-seq.md) **done**） | Desktop / XR の通常 Grab 手放しで dirty `POS_{X,Y,Z}` をクライアント発 `EditProposal` で Scene Store へ 1 回確定 | 案 A（既存権限・SoftLease 経路）。切断時自動 Commit・回転は非保証 |

### 4.2 L — Laser（Resonite 流）

参照: [Resonite Laser Settings](https://www.resonitemagazine.com/components/lasersettings/) · 正本 §6.2 · 実装 [`client/app/src/spatial_lens/laser.rs`](../../client/app/src/spatial_lens/laser.rs) · XR は [`wgpu_session.rs`](../../client/app/src/surface/xr/wgpu_session.rs)

| ID | 内容 | 備考 |
|:---|:---|:---|
| **L0** | **Primary 表示ゲート** | `primary < laser_show_primary_min`（既定 **0.1**）でビーム非描画。`≥ 0.1` で表示。Grab/UI 二値しきい値（現行 ≈0.7）とは **別パラメータ** |
| **L1** | Settings に Laser 項目を露出・永続化 | [x00ee](slices/x00ee-laser-settings-l1.md) **done**。下表写像 → `InteractionLaserConfig` / `laser.json` |
| **L2** | XR ビーム向きに角度変調スムージング本配線（[x00f5](slices/x00f5-laser-xr-smooth-l2.md) **done**） | draw／Dash／Grab／Context 同一レイ；open は snap→smooth freeze |
| **L3** | ベジェ描画（[s-554](slices/world-editing/s-554-xr-laser-bezier-and-tip-grab.md) **done**）・Stickiness/Press-Lock・Cursor 倍率・ShowInDesktop（[#556](https://github.com/FRICK-ELDY/alchemy/issues/556) **done**） | x00bd 非保証の仕上げ完了 |

**L2 契約（[x00f5](slices/x00f5-laser-xr-smooth-l2.md)）**

| 保証する | 保証しない |
|:---|:---|
| XR ワールド／UI レーザーの向きに、L1 の `laser_smooth_speed` / modulate_* を本配線 | Desktop 経路の新規スムージング（既存 Desktop 挙動は非対象のまま） |
| Settings / `laser.json` の既存キーを読み、XR セッション側へ反映（描画＋同一レイの Dash／Grab／Context ヒット） | L3（ベジェ・ShowInDesktop ビーム描画・Cursor 倍率） |
| Context open／re-anchor は当該手を `snap_direction` してから **smooth 向きで freeze**（leave／draw と同一レイ） | XR Stickiness；新規クレート；プロトコル変更 |
| トラッキング再取得・hotswitch 復帰、および **連続 N フレーム** `!should_render` 後の復帰で `snap_direction`（短い空フレームでは smooth 維持） | |
| Primary 表示ゲート（L0）・Grab/UI 二値しきい値は不変；既存 `update_smoothed_direction` 再利用 | |

**LaserSettings 写像**

| Resonite | Alchemy |
|:---|:---|
| SmoothSpeed | `laser_smooth_speed` |
| ModulateStartAngle | `modulate_start_angle_deg` |
| ModulateEndAngle | `modulate_end_angle_deg` |
| ModulateExponent | `modulate_exponent` |
| ModulateSpeedMultiplier | `modulate_speed_multiplier` |
| StickThreshold | `laser_stickiness`（改名可） |
| ShowInDesktop | `show_lasers_in_desktop_mode`（**追加**） |
| （Alchemy）表示しきい値 | `laser_show_primary_min`（既定 0.1）（**追加**） |

**Alchemy Laser Default（Settings Reset 先・XR/Dash 体感）**

| 項目 | 現行既定 | 備考 |
|:---|---:|:---|
| `laser_smooth_speed` | **0.0** | `≤0` → raw パススルー（Dash 反応を優先した Alchemy 選択） |
| `modulate_start_angle_deg` | **0.0** | Smooth＞0 時の変調開始 |
| `modulate_end_angle_deg` | **18.0** | Smooth＞0 時の catch-up カーブ |
| `modulate_exponent` | **1.8** | 同上 |
| `modulate_speed_multiplier` | **8.0** | 同上 |
| `laser_stickiness` | **0.0** | 吸着オフ（上げると UI 吸い付き） |

**Resonite との関係:** パラメータ名は LaserSettings 写像のまま。レゾマガの「全フィールド既定 0」は **Resonite 出荷プリセットとみなさない**（不正確の可能性）。実機 Settings の数値は未ピン止め。Alchemy の 0 既定は **本プロジェクトで反応が早まった** Empiric 採用。

新規 boot・欠損 `laser.json`・**Reset defaults** は現行既定へ。既存 `laser.json`（例: x00f5 の 5/2°/45°）は上書きしない（明示 Reset まで旧値維持）。

### 4.3 T — Text / 多言語（描画とカタログを分離）

正本: Lens アーキ §4.2 / §5 危険①③ · Expansion **E2-1**

| 層 | 対象 | 設計 | 現状 |
|:---|:---|:---|:---|
| **A** | ライブ数値 | **Zero-String / DirectNumber**（`format!` 禁止） | **実装済み**（x00bc） |
| **B / T1** | ASCII・数字・アイコン | Tier 1 Static MSDF Atlas → `MsdfGlyph` | **done**（[x00ed](slices/x00ed-static-msdf-t1.md)；疑似 MSDF R=G=B） |
| **C / T2** | CJK・絵文字・ノード名・チャット | Tier 2 オンデマンド raster + LRU（表示中のみ） | **done**（[x00fe](slices/x00fe-ui-text-cjk-t2.md); `cosmic-text`+`etagere`・クライアント同梱 OFL） |
| **文言カタログ** | 公式 UI 固定文言 | message id → ロケール解決 → **解決後 UTF-8 を MsdfGlyph へ** | client 正本なし（描画器の後でよい） |
| **入力** | Active Focus 1 枠 / XR IME | 危険③ · E2-1 | Desktop IME 口は F3。VR 公式 KB は [x0101](slices/x0101-ui-official-virtual-keyboard.md)。XR OS IME 候補ブリッジは [x0102](slices/x0102-ui-xr-ime-candidate-bridge.md) **done** |

**やらない:** 全漢字の事前ベイク。ライブ数値を String / カタログに載せる。

### 4.4 G — Glass（公式ダッシュ見た目）

添付コンセプト（半透明・縁ハイライト・カードレイアウト）を本番目標とする。現行 Dash / Lens は **1 パネル＝1 板＋`GpuUiPrim`**（`instanced_prim`・foundation F2 done）。フルスクリーン grab-pass ブラーを第一本番にしない。

参照: Lens 正本 §5 危険② · [`GpuUiPrim` / `rounded_box_payload`](../../client/app/src/spatial_lens/prim.rs) · [`instanced_prim.wgsl`](../../client/app/src/spatial_lens/shaders/instanced_prim.wgsl) · 現行色定数 [`dash.rs`](../../client/app/src/system_ui/dash.rs)

| ID | 内容 | 注意 |
|:---|:---|:---|
| **G0** | 軽量ガラス語彙の契約＋実装：半透明＋縁 glow＋内側グラデ。**背景ブラーなし**。シェル板だけでなく Card / Chrome / Control / Field も同じ語彙 | [x00ec](slices/x00ec-glass-material-g0.md) **done**。標準 α≈0.92。トークン・payload・シェーダ式は本節が正本 |
| **U0** | XR 板 Dual（撤回） | [x00f6](slices/x00f6-dash-plate-u0.md) **reverted** → [dash_single_board_plan.md](dash_single_board_plan.md) |
| **G1** | アクティブ最前面板だけの任意 blur / downsample | VR 90Hz が保てるときだけ。本線初期にしない |

#### G0 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 役割トークン（下表）と RoundedBox payload 意味（角丸・縁・glow） | 背景ブラー / grab-pass / downsample glass（→ G1） |
| インスタンス板（`fs_prim`）での内側縦グラデ＋縁 soft glow | Dash Dual 板（x00f6 reverted）。単一板見た目は → [dash_single_board_plan.md](dash_single_board_plan.md) |
| Desktop / XR / 将来 Web で **同一トークン＋同一 WGSL** | DOM/CSS `backdrop-filter`・プラットフォーム別マテリアル |
| LOD2 板色を `ShellFill` 系に揃えること | MSDF / CJK（→ T）・Facet 並べ替え（→ Fc・**deferred**） |

#### 役割トークン（既存 `dash.rs` 色を基準に正規化）

実装時は 1 箇所の Rust 定数（例: `spatial_lens` または薄い `system_ui/glass.rs`）へ落とす。散在リテラルを増やさない。

| 役割 | 用途 | 基準色（現行） | α / 備考 |
|:---|:---|:---|:---|
| `ShellFill` | パネル外枠板 | `BG` `(0.06, 0.07, 0.09)` | **0.92**（危険②標準） |
| `ShellBorder` | 外枠縁ハイライト | 明度を上げたニュートラル（新規定数可） | 低 α。glow のベース色 |
| `ChromeFill` | 上下バー | `BAR` `(0.10, 0.11, 0.14)` | ≤0.96、ほぼ不透明寄り |
| `CardFill` | カード／パネル内面 | ≈`(0.11–0.13, …)` 系 | Shell よりわずかに明るく・α 高め可 |
| `ControlIdle` | ボタン／タブオフ | `BTN` / `CLOSE_BTN` | Depth Write 対象（不透明寄り） |
| `ControlHot` | ホバー | `ICON_HOT` | |
| `FieldIdle` / `FieldFocus` | 入力欄 | `FIELD` / `FIELD_FOCUS` | |
| `Accent` / `Danger` / `Text` / `Muted` | 意味色・文字 | 現行どおり | 文字は α=1 |

コンテンツ固有カード色（`OFFICIAL_CARD` / `FED_CARD` / `CUSTOM_CARD` 等）は **Accent 系オーバーレイ**として残す。ガラス基材（α・角丸・縁・glow）は上表の共通トークンに乗せる。

#### RoundedBox payload（64B 契約を壊さない）

既存 `rounded_box_payload(corner_radius, border_thickness, glow)`:

```text
payload = [corner_radius, border_thickness, glow, 0]
```

| フィールド | 意味 | 標準値 |
|:---|:---|:---|
| `corner_radius` | px | Shell 12–16 / Card 8 / Control 6 |
| `border_thickness` | px | Shell 1.5 / Card 1 / Control 1 |
| `glow` | 縁外側の安価 soft edge 強度（0=OFF） | 通常 0–0.25。**アクティブ最前面板の Shell のみ** ≤1.0 |
| `payload.w` | 予約 | **当面 0**。内側縦グラデは UV 固定式（パラメータを増やさない＝軽さ優先） |

実装（[x00ec](slices/x00ec-glass-material-g0.md)）: `payload.z` glow を `instanced_prim.wgsl` が参照。Shell prim は **`shell_rect_inset`（inset = `border_t + 6×glow` の active 到達幅で固定）**し、clip＝板全面でも外側 soft glow が落ちない。hover で glow 強度だけ変わり、シェル枠はジャンプしない。

**active glow:** レーザー／ホバーが乗った最前面板の Shell のみ ≤1.0（`hovered_binding != 0`）。単一 Lens が visible なだけでは idle（0.20）。選択行はシェル glow を上げない。

#### シェーダ見た目（ブラーなし・1 パス）

`fs_prim` RoundedBox 分岐の仕様:

1. 既存 SDF fill + border
2. **内側グラデ**: prim 局所 `local_uv.y` で fill RGB を ±数 % だけ混ぜる（追加テクスチャサンプルなし）
3. **縁 glow**: `glow > 0` のとき `smoothstep` で外側に `ShellBorder` / border 色を薄く足すだけ（CPU 側インセット前提）
4. **LOD2**（`lod_level >= 2`）: 中身 prim を描かず板色のみ。WGSL リテラルは `glass::LOD2_SHELL` / `lod2_wgsl_vec4_literal()` と一致させる（gpu テストで固定）

**禁止（G0）:** フルスクリーン／パネル単位の背景ブラー、2 パス以上の glass、プラットフォーム分岐マテリアル、CPU Canvas 側だけの別ガラス表現を本番とすること。

#### プラットフォーム統一（Desktop / XR / Web）

| 規則 | 内容 |
|:---|:---|
| **単一 SSoT** | トークン表は本節。実装定数は 1 モジュール。Web 到着時も同じ定数＋同じ WGSL |
| **板経路が本保証** | 角丸・glow・内側グラデはインスタンス板経路（`instanced_prim`）でのみ本保証 |
| **インスタンス板が本線** | Desktop/XR とも頭前空間板＋`SpatialLensGpu`（x00f8）。角丸・glow は `instanced_prim` で本保証 |
| **Web** | surface 未実装でもマテリアル分岐を作らない。CSS glass / `backdrop-filter` は採用しない |

```text
DashGlassTokens → RoundedBox pack → instanced_prim.wgsl
                      ↓                ↓
              Desktop / XR（今）    Web（将来・同一）
```

#### G0 / U0 / G1 境界

| ID | 保証 | 非保証 |
|:---|:---|:---|
| **G0** | トークン＋RoundedBox 見た目（グラデ・glow・α）の契約と実装 | Dash 全板移行完了、blur |
| **U0** | XR 板 Dual（[x00f6](slices/x00f6-dash-plate-u0.md) **reverted**） | 単一空間板は [dash_single_board_plan.md](dash_single_board_plan.md) |
| **G1** | アクティブ 1 枚の任意 blur（実測後） | 本線初期 |

### 4.5 Fc — Facet 土台（**deferred・枠のみ**）

> **status:** `deferred` · **スライス未発行・本線では当面実装しない**（枠は残す。恒久廃止ではない）  
> 既存の公式語彙（[x000f](slices/x000f-dash-facet-minimal.md) `FacetId` / Pinned Exit / `DashRoot`）は維持。並べ替え・ユーザー追加・装着 API は開かない。

**理由:** ダッシュには認証・Room・権限など触られたくない情報が多い。ユーザー拡張 Facet を開けると、公式シェルへの近接・将来の「プログラム付き Facet」へ進んだときの監査・対応コストが跳ね上がる。需要確定まで拡張しない。

**再開条件（Fc0–Fc6 枠・いずれも満たすまで着手しない）:**

1. 強いユーザー要望  
2. **マウント信頼境界の設計** — 誰が何をダッシュ／個人空間に載せられるか・公式シェル（auth / Room / 権限 UI）との隔離。Fc0–Fc6 の設計対象は **並べ替え・装着 API・レイアウト**まで  

**含めない（別決・より高いハードル）:** 実行可能 Facet／任意コード実行。defer の動機には挙げるが、Fc0–Fc6 再開の必須設計対象にはしない。必要なら別帯・別人承認。

参照: [Resonite Facets](https://wiki.resonite.com/Facets) · 既存 [x000f](slices/x000f-dash-facet-minimal.md)

| ID | 内容（枠・未実装） |
|:---|:---|
| **Fc0** | `FacetInstance` / `DashGrid` スロットモデル（個人・Room 非公開）。Pinned Exit 維持 |
| **Fc1** | UI Edit Mode ＋ 公式 Facet のグリッド装着・並べ替え・リサイズ |
| **Fc2** | レイアウト永続（ローカル → 将来 Vault） |
| **Fc3** | マウント API（公式プレースホルダ / 薄いスキーマ解釈） |
| **Fc4** | Inventory「Spawn Facet」→ 個人空間（中身は段階導入） |
| **Fc5** | Facet Anchors（Hand / Forearm / View）。userspace・自分だけ |
| **Fc6** | Settings 行 → Facet 化（六点 tear-off 相当） |

**契約（枠を再開する場合も維持）:** UI 部品を空間 Slot にしない。Dash 変更は Room に載せない。Pinned は外し不可。

### 4.6 U — UIX（公式経路 → 後段のユーザー中身）

参照: [Resonite UIX](https://wiki.resonite.com/UIX) · Lens 正本 `CustomUIX` · 危険④（dirty 時のみ Flex）

| ID | 内容 |
|:---|:---|
| **U0** | XR 板 Dual（[x00f6](slices/x00f6-dash-plate-u0.md) **reverted**） |
| **U-R\*** | 単一空間板差し替え（[dash_single_board_plan.md](dash_single_board_plan.md)） |
| **U1** | 公式 UI のデータ駆動（単一経路のあと・コードハードコードから剥がす） |
| **U2** | ユーザー CustomUIX（Scene Store 疎データで共同編集可能な中身） |
| **U3** | ワールド制御盤の本格結線（Dual-AST は別本線。Facet 拡張とは独立） |

**U-R\*** / **U1** は公式 UI のまま進められる（Fc 前提ではない）。**U2** は Facet 拡張と同系の信頼境界（誰の中身をどこに載せるか）が要る — Fc deferred 中は本線優先にしない。**U2 より前に Resonite 流 Slot ツリー UIX を再発明しない。** Dual 板の再導入は [dash_single_board_plan.md](dash_single_board_plan.md) の条件を満たすまで禁止。

### 4.7 E — Expansion（並走・後段）

[memo/alchemy-expansion.md](memo/alchemy-expansion.md) のまま。

| ID | 内容 | 本正本での位置 |
|:---|:---|:---|
| E1-1 | SkeletonPosePage / Morph SoA + GPU skinning | F2-2 の後が自然 |
| E1-2 | Async PSO + PBR フォールバック | カスタムシェーダー投入前に器だけ先行可 |
| E1-3 | LOD / KTX2 低優先度ビルド | x0085 系と矛盾させない |
| E2-1 | MSDF + XR IME | **T2 と同一帯** |
| E2-2 | ローカル CAS Pin + LRU GC | 長時間運用。体験本線と直交し並走可 |

---

## 5. スライス発行ルール

1. **1 Wave 項目 ≈ 1 スライス**。[ロードマップ管理ルール](README.md#管理ルール)に従い、必要なら F0-1 のような計画内の区分は slug に含める。
2. 各スライスに **保証する / しない** を必ず書く。体感で何が直るか **1 文**を目標に含める。
3. **新規依存クレート**（例: `cosmic-text`, `etagere`, `taffy`, rapier）は guardrails どおり **人承認**。未承認で足さない。
4. `shared-sim` に OS スレッド・`Instant`・wgpu・ソケットを持ち込まない。
5. セキュリティ境界（Room Token / ManifestSeal / actor_id / AEAD）を弱めない。
6. 発行と進捗の記録は個別スライスに閉じる。本計画と品質本線は、体験の方針や優先順位そのものを変更するときに更新する。

### 関連スライスと後続候補

| スライス | Wave | 要約 |
|:---|:---|:---|
| [x00f6](slices/x00f6-dash-plate-u0.md) | U0 | Dual 板撤回 |
| [x00f7](slices/x00f7-ui-core-f1.md) | foundation F1 | ui-core 新設・Theme←glass・PaintList・wasm CI |
| [x00f8](slices/x00f8-ui-instanced-f2.md) | foundation F2 | 共通インスタンス描画 |
| [x00f9](slices/x00f9-ui-text-f2.5.md) | foundation F2.5 | `ui-text` T1・同梱フォント・5x7 廃止 |
| [x00fa](slices/x00fa-ui-desktop-hit-f3.md) | foundation F3 | Desktop 画面空間・hit 共有・IME 受け口 |
| [x00fb](slices/x00fb-ui-settings-view-f4.md) | foundation F4.1 | Settings `view` overlay・chrome dirty skip・ヒット＝描画 |
| [x00fc](slices/x00fc-ui-home-exit-view-f4.md) | foundation F4.2 | Home / Exit `view` overlay |
| [x00fd](slices/x00fd-ui-mainhub-room-inventory-f4.md) | foundation F4.3 | MainHub / Room / Inventory / Step1 `view` |
| [x00fe](slices/x00fe-ui-text-cjk-t2.md) | T2 / E2-1 描画 | cosmic-text+etagere・クライアント同梱 Noto Sans JP |
| [x00ff](slices/x00ff-ui-paint-adapter-removal-f4.md) | foundation F4 | chrome/enter `view`・`paint_adapter`→`paint` |
| [x0100](slices/x0100-ui-context-radial-view.md) | radial view | context_radial `AdaptedLayout` 直構築 |
| [x0101](slices/x0101-ui-official-virtual-keyboard.md) | 公式仮想 KB | VR 独立ボード・Active Focus 文字供給（Desktop は OS/IME） |
| [x0102](slices/x0102-ui-xr-ime-candidate-bridge.md) | XR IME | OS 候補 strip・VR KB→IME inject（Windows IMM） |
| [x0103](slices/x0103-ui-spatial-lens-view-f5.md) | F5.1 | Lens → AdaptedLayout |
| [x0104](slices/x0104-ui-lod1-bake-f5.md) | F5.2 | LOD1 ベイク |
| [x012a](slices/x012a-inspector-net-volatile-scrub.md) | F1-3 後続 | Desktop `…/scrub` → Frame overlay |

後続候補: F2 AvatarRig の host 配線。

**操作感（Desktop / VR）** — 分割正本 [memo/desktop-vr-controls-slice-plan.md](memo/desktop-vr-controls-slice-plan.md):

| スライス | 要約 | status |
|:---|:---|:---|
| [s-694](slices/world-editing/s-694-desktop-gaze-locomotion-modifiers.md) | 視線 WASD + Shift 加速 + Z 半速 | done |
| [s-695](slices/world-editing/s-695-desktop-rmb-only-grab.md) | Desktop Grab = RMB のみ | done |
| [s-696](slices/world-editing/s-696-desktop-shift-scroll-item-scale.md) | Shift+scroll アイテム Scale | done |
| [s-697](slices/world-editing/s-697-xr-bimanual-grab-scale.md) | VR 両手 Grab Scale | done |
| [s-698](slices/world-editing/s-698-context-scale-mode-toggle.md) | Context Scale＝ユーザースケール | done |
| [s-699](slices/world-editing/s-699-desktop-ctrl-scroll-self-scale.md) | Ctrl+scroll 自身 Scale | done |
| [s-700](slices/world-editing/s-700-desktop-pov-f5-toggle.md) | F5 POV 切替 | done |
| [s-701](slices/world-editing/s-701-dev-tool-tip-open-inspector.md) | Dev Tool tip → Inspector（Desktop MVP: 黄色 `ConeMesh`+`ConeCollider` プレハブ・`U`/Context 装備・LMB 先端選択・`I`/`R`/Context Open Inspector） | done |

**プロシージャル Box（第2波正道 · [s-738](slices/world-editing/s-738-slot-hierarchy-e2e-architecture.md)）** — 設計正本 [memo/resonite-like-procedural-box-design.md](memo/resonite-like-procedural-box-design.md) §5.1 · 計画 [memo/resonite-like-slot-hierarchy-plan.md](memo/resonite-like-slot-hierarchy-plan.md):

> **本線:** 資産 Slot 分離（`assets/{mesh,material}`）＋ MeshRenderer **明示** ComponentRef ＋ ObjectRoot スコープ Grab。Material-only `HALF_EXTENT` 描画フォールバックは削除済み（[s-737](slices/world-editing/s-737-procedural-box-legacy-path-removal.md)）。

**本線 A — +B 階層マクロ（推奨 · [s-736](slices/world-editing/s-736-create-box-slot-hierarchy-macro.md)）**

1. Desktop Live で Inspector 左 **+B**
2. Hierarchy に `box`／`assets`／`view`／`mesh`／`material`／`render` が出ること
3. 見える（半寸法 `0.5`）・掴める（RMB；**ObjectRoot=`box` が動く**）こと

目標階層: `box(ObjectRoot+Grabbable)` / `assets/{mesh,material}` / `view/render(MeshRenderer+BoxCollider)`。

**本線 B — 手作業で §5.1 階層を積み上げ**

1. Desktop Live で Context → **New Entity**（ルート Empty＝`box`）
2. Inspector 右ペインで子を作り、親子を次のとおり組む: `box` → `assets` → `{mesh, material}`、および `box` → `view` → `render`
3. Attach: `box`← Data/`ObjectRoot`＋Interaction/`Grabbable`；`mesh`← Assets/`BoxMesh`；`material`← Assets/`PBS Metallic`；`render`← Rendering/`MeshRenderer`＋Physics/`BoxCollider`
4. `MeshRenderer` の mesh／material に **明示** ComponentRef を Set（`0`／未設定＝非描画）
5. 見える（半寸法 `0.5`）・掴める（RMB；**ObjectRoot=`box` が動く**）こと

非保証（第2波）: Room Save／再シード後の永続（S12）、Web Guest パリティ、BakeMesh、複数 Material、SpawnPrefab 原子化。

**Phase1 互換（同一 Entity 6 種 · 学習用 · [s-718](slices/world-editing/s-718-procedural-box-authoring-e2e.md)）** — +B の出力ではないが手作業で再現可。MeshRenderer は明示 Ref 必須（[s-734](slices/world-editing/s-734-explicit-mesh-renderer-refs.md)）。

1. Context → **New Entity** → 同一 Entity に ObjectRoot／Grabbable／BoxMesh／PBS Metallic／MeshRenderer／BoxCollider を Attach
2. MeshRenderer に明示 Ref → 見える・掴める（同一 Entity Grab）

着陸スライス: [s-733](slices/world-editing/s-733-cross-entity-component-ref.md)–[s-738](slices/world-editing/s-738-slot-hierarchy-e2e-architecture.md)（[#733](https://github.com/FRICK-ELDY/alchemy/issues/733)–[#738](https://github.com/FRICK-ELDY/alchemy/issues/738)）。

---

## 6. 他本線との境界

| 混ぜない | 理由 |
|:---|:---|
| Drive Git / VCS 詳細パネル | 体験本線ではない（並行候補のまま） |
| 規模 CCU KPI | [spatial_interest.md](spatial_interest.md) のみ |
| 剛体ソルバ本実装 | 人承認・別決 |
| Spot-Check 統計 | Proprietary |
| 品質本線の契約改変を「見た目のため」に行うこと | 先祖返り・SSoT 並存を再発させる |

---

## 7. 関連リンク（外部）

- [Resonite Laser Settings（レゾマガ）](https://www.resonitemagazine.com/components/lasersettings/)
- [Resonite UIX](https://wiki.resonite.com/UIX)
- [Resonite Facets](https://wiki.resonite.com/Facets)

---

## 8. 改訂メモ

| 日付 | 内容 |
|:---|:---|
| 2026-11-28 | 初版。品質本線クローズ後の体験本線として F/L/T/G/Fc/U/E を固定。次着手候補 L0 / F0-1 |
| 2026-11-28 | x00ea L0 発行・done。次着手候補 x00eb F0-1 |
| 2026-11-28 | x00eb F0-1 TELEPORT GPU snap done。次着手候補 x00ec F0-2 |
| 2026-11-28 | G0 軽量ガラス・マテリアル契約を §4.4 に固定（トークン・payload・シェーダ・Win/Web 統一・G0/U0/G1）。実装スライスは未発行 |
| 2026-11-28 | [x00ec](slices/x00ec-glass-material-g0.md) G0 done（glass トークン・Uber-SDF glow/グラデ・Dash 過渡色）。次候補 x00ed F0-2 |
| 2026-11-28 | G0 レビュー修正: Shell `glow_pad` インセット、active＝hover のみ、LOD2 リテラル同期、GlassColor packed 導出、正本陳腐記述削除 |
| 2026-11-28 | G0: inset=`border_t+6×glow`（active 固定）・`shell_glow_extent_wgsl_expr` 同期・hover でシェル枠非ジャンプ |
| 2026-11-28 | [x00ed](slices/x00ed-static-msdf-t1.md) T1 Static MSDF done（512² atlas・MsdfGlyph・DirectNumber アトラス桁）。次候補 x00ee F0-2 |
| 2026-11-28 | [x00ee](slices/x00ee-laser-settings-l1.md) L1 Settings ↔ InteractionLaserConfig 着手。次候補 x00ef F0-2 |
| 2026-11-28 | [x00ee](slices/x00ee-laser-settings-l1.md) L1 done（Settings Laser 節・laser.json・Desktop/XR cfg 反映）。次候補 x00ef F0-2 |
| 2026-11-28 | x00ee レビュー追随: 体感文を XR=Primary / Desktop=smooth·stick に揃える・Laser レイアウト定数一本化・prefs 非同期 coalesce・非有限 clamp |
| 2026-11-28 | x00ee prefs: spawn 失敗 sync drain・`flush_blocking`（exit）・FLUSHING 中 kick 抑止・join を lock 外へ |
| 2026-11-28 | [x00ef](slices/x00ef-depth-bucket-hierarchy.md) F0-2 Depth Bucket done（locals・契約 A・Step 3）。次 [x00f0](slices/x00f0-bitmask-edge-observer.md) |
| 2026-11-28 | [x00f0](slices/x00f0-bitmask-edge-observer.md) F0-3 bitmask edge done。[x00f1](slices/x00f1-pending-local-ops-wire.md) F0-4 Grab↔PendingLocalOps done。次候補 F1-1 |
| 2026-11-28 | [x00f2](slices/x00f2-inspector-setfield-commit.md) F1-1 Inspector POS スクラブ → SetField Commit done。次候補 F1-2 |
| 2026-11-28 | [x00f3](slices/x00f3-soft-lease-visibility.md) F1-2 SoftLease 見える化 done（EditCommit holder・Lens chrome）。次候補 F1-3 |
| 2026-11-28 | [x00f4](slices/x00f4-drag-volatile-commit.md) F1-3 着手（多軸まとめ＋契約固定）。後続未発行: ネット揮発スクラブ / Grab 離し姿勢 Commit |
| 2026-11-28 | [x00f4](slices/x00f4-drag-volatile-commit.md) F1-3 done（POS 多軸 1 proposal・2D scrub・Host バッチ）。後続未発行: ネット揮発スクラブ / Grab 離し姿勢 Commit。次候補 Fc0 / L2 |
| 2026-11-28 | x00f4 レビュー追随: POS 多軸 verify-all-then-queue・Curr プレビュー追従・secondary デッドゾーン・原子性回帰 |
| 2026-11-28 | **Fc 拡張を deferred**（枠 Fc0–Fc6 は残す・本線着手外）。理由: Dash 機密／将来プログラム Facet の信頼境界未整備。次着手 **L2**。U0/U1 は Fc 非依存に整理 |
| 2026-11-28 | レビュー追随: 目的文を「当面／deferred」に揃え・L2 契約メモ・§5 次スライスを x00f5/L2 へ・Fc 再開条件をマウント境界に限定（実行可能 Facet は別決） |
| 2026-11-28 | [x00f5](slices/x00f5-laser-xr-smooth-l2.md) L2 done（XR smooth / modulate_* 本配線・描画＝Dash／Grab 同一レイ）。次着手 T2/E2-1 または U0（`x00f6`） |
| 2026-11-28 | x00f5 レビュー追随: Context freeze＝snap→smooth（同一レイ）・reacquire/hotswitch snap・near-opposite フォールバック |
| 2026-11-28 | x00f5 追随: `snap_and_freeze_context` 集約・`!should_render` でも had クリア・§4.2 L2 表をスライスに揃える |
| 2026-11-28 | x00f5 追随: empty は連続 N のみ snap・`XrLaserHands` に smooth state 集約 |
| 2026-11-28 | Laser Default を XR 体感寄せ（5/2°/45°/0.75/8/0.2）＋ Settings Reset；旧 12/18 例示との差を §4.2 表で明示 |
| 2026-11-28 | Laser Default を Smooth/Start/Stick **0**（`≤0` raw パススルー）。x00f5=5 より Dash 反応が速い Empiric。レゾマガ全0＝Resonite 既定とは書かない |
| 2026-11-28 | [x00f6](slices/x00f6-dash-plate-u0.md) **U0 ready** 発行（Dash＝1 板＋Shell/Chrome prim。本文全移行は U0.1）。次着手 U0 実装。空き `x00f7` |
| 2026-11-28 | [x00f6](slices/x00f6-dash-plate-u0.md) **U0 done**（`pack_official_dash`・XR のみ板＋`plate_chrome`／Desktop は fullscreen overlay）。次 U0.1 または T2 |
| 2026-11-29 | [x00f6](slices/x00f6-dash-plate-u0.md) **reverted**（Dual 撤回）。U0.1 草稿破棄。差し替え正本 [dash_single_board_plan.md](dash_single_board_plan.md)。次 U-R1（`x00f7` 想定） |
| 2026-11-29 | Dash UI 土台の設計正本 [dash_ui_foundation.md](dash_ui_foundation.md) を作成（直接インスタンス描画・`NodeKey` と `view` API・Radix / Tailwind / shadcn 系トークン・MSDF とラスタの 2 アトラス・F2 で旧 CPU Canvas 削除）。切り出し: [user_font_plan.md](user_font_plan.md) / [web_surface_plan.md](web_surface_plan.md)。次 F1（`x00f7` 想定） |
| 2026-11-29 | [x00f7](slices/x00f7-ui-core-f1.md) F1 発行・実装（`alchemy-ui-core`・Theme が glass トークン SSoT・wasm CI） |
| 2026-11-29 | [x00f8](slices/x00f8-ui-instanced-f2.md) foundation F2 草稿（S1 パイプライン → S2 アダプタ → S3 Dash 切替+CPU Canvas 削除 → S4 dirty/Lens） |
| 2026-11-29 | x00f8 **S1**: `instanced_prim.wgsl`・Lens 本線を 1 prim=1 quad に切替（`uber_sdf` は S4 まで残置） |
| 2026-11-29 | x00f8 **S2**: `paint_adapter`（DrawCmd→PaintList→GpuUiPrim、本番未配線） |
| 2026-11-29 | x00f8 **S3**: Dash cutover（CPU Canvas / overlay 削除・頭前板一本） |
| 2026-11-29 | x00f8 **S4 done** / **F2 done**: dirty/partial `upload` + `uber_sdf` 削除。次 **F2.5**（`ui-text`、スライス未発行） |
| 2026-11-29 | [x00f9](slices/x00f9-ui-text-f2.5.md) foundation F2.5 発行（`ui-text` T1・同梱フォント・5x7 廃止） |
| 2026-11-29 | x00f9 **done**: `alchemy-ui-text`・Source Sans 3 MSDF/ラスタ bake・5×7 削除。次 **F3** |
| 2026-11-29 | [x00fa](slices/x00fa-ui-desktop-hit-f3.md) foundation F3 **done**: Desktop 画面空間・`hit.rs` 共有・IME 受け口。次 **F4** |
| 2026-11-29 | [x00fb](slices/x00fb-ui-settings-view-f4.md) foundation F4.1 **done**: Settings overlay・時計/FPS は tree のみ・ヒット＝描画テスト。次 **F4.2**（Home / Exit `view`） |
| 2026-11-29 | [x00fc](slices/x00fc-ui-home-exit-view-f4.md) foundation F4.2 **done**: Home / Exit / Step2 を page overlay へ。次 **F4.3**（MainHub / Room / Inventory） |
| 2026-11-30 | [x00fd](slices/x00fd-ui-mainhub-room-inventory-f4.md) foundation F4.3 **done**: MainHub / Room / Inventory / Step1。次 **アダプタ削除（F4 完了）** または F5 / T2 |
| 2026-11-30 | [x00fe](slices/x00fe-ui-text-cjk-t2.md) T2/E2-1 描画 **done**: 案A cosmic-text+etagere・クライアント同梱 OFL・Tier2 2048 R8。次 **F4 完了 / F5 / XR IME 後続** |
| 2026-11-30 | [x00ff](slices/x00ff-ui-paint-adapter-removal-f4.md) foundation F4 完了 **done**: chrome/enter `view`・Dash pack から adapt 除去・`paint_adapter`→`paint`。次 **F5 / XR IME / radial view** |
| 2026-11-30 | [x0100](slices/x0100-ui-context-radial-view.md) context_radial `view` **done**: `build_context_view`・`pack_board` Adapted 入力・本番 adapt 除去。次 **F5 / XR IME** |
| 2026-11-30 | [x0101](slices/x0101-ui-official-virtual-keyboard.md) 公式仮想 KB **done**: VR 独立ボード・Active Focus 文字供給・Hide でフォーカス解除。次 **XR IME** または **F5** |
| 2026-12-01 | [x0102](slices/x0102-ui-xr-ime-candidate-bridge.md) XR IME OS 候補ブリッジ **done**: Companion IMM・KB inject・Preedit/候補 strip。次 **F5** |
| 2026-12-01 | [x0103](slices/x0103-ui-spatial-lens-view-f5.md) foundation F5.1 **done**: Lens `build_lens_view`→AdaptedLayout→pack・DirectNumber 維持。次 **F5.2 LOD1** |
| 2026-12-01 | [x0104](slices/x0104-ui-lod1-bake-f5.md) foundation F5.2 **ready**: LOD1 bake・距離ヒステリシス |
| 2026-12-01 | [x0104](slices/x0104-ui-lod1-bake-f5.md) foundation F5.2 **done**: LOD1 bake・mip・Desktop Lens 距離 LOD。次 後続（ネット揮発 / Grab 離し / F2 AvatarRig） |
| 2026-12-05 | [x012a](slices/x012a-inspector-net-volatile-scrub.md) Inspector ネット揮発スクラブ **done**: `…/scrub` → host Frame overlay・離しは x00f4 Commit |
| 2026-12-09 | [#556](https://github.com/FRICK-ELDY/alchemy/issues/556) L3 仕上げ **done**: XR Dash/Context Stickiness・Press-Lock 本配線（吸着点へベジェしなり）、コンテキスト別先端カーソル倍率（Grab/Interaction/Text/Slider）、Desktop `show_lasers_in_desktop_mode` 3D ビームオーバーレイ描画 |
| 2026-11-28 | x00f6 レビュー追随: Desktop は fullscreen ディム維持（板非載）・XR のみ `plate_chrome`・タブ MSDF 正／CPU ラベル抑制・Close 装飾撤去・`QUAD_*=DASH_*` |
| 2026-12-14 | Desktop/VR 操作感をスライス化（[desktop-vr-controls-slice-plan.md](memo/desktop-vr-controls-slice-plan.md) · [s-694](slices/world-editing/s-694-desktop-gaze-locomotion-modifiers.md)–[s-701](slices/world-editing/s-701-dev-tool-tip-open-inspector.md)） |
| 2026-12-14 | [s-694](slices/world-editing/s-694-desktop-gaze-locomotion-modifiers.md) Desktop 視線 WASD + Shift 加速 + Z 半速 **done** |
| 2026-12-14 | [s-695](slices/world-editing/s-695-desktop-rmb-only-grab.md) Desktop Grab = RMB のみ **done** |
| 2026-12-14 | [s-696](slices/world-editing/s-696-desktop-shift-scroll-item-scale.md) Desktop Shift+scroll アイテム Scale **done** |
| 2026-12-14 | [s-697](slices/world-editing/s-697-xr-bimanual-grab-scale.md) VR 両手 Grab Scale **done** |
| 2026-12-16 | Resonite 風 Box **第2波** 計画・スライス発行（[resonite-like-slot-hierarchy-plan.md](memo/resonite-like-slot-hierarchy-plan.md) · [s-733](slices/world-editing/s-733-cross-entity-component-ref.md)–[s-738](slices/world-editing/s-738-slot-hierarchy-e2e-architecture.md)） |
| 2026-12-16 | [s-738](slices/world-editing/s-738-slot-hierarchy-e2e-architecture.md) 階層 E2E + architecture: Feel 本線を §5.1／+B に更新。資産 Slot 分離・明示 Ref・ObjectRoot Grab を保証表へ反映 |
