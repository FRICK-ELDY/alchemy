# Alchemy メモ — ライティング（`FrameLights`）・影・焼き込みと PBS / lilToon / Dual-AST の進め方

* **種別**: `memo/` 提案。正本ではない
* **日付**: 2026-12-09
* **関連**: [`../feel_edit_experience.md`](../feel_edit_experience.md) · [`alchemy-expansion.md`](alchemy-expansion.md)（E1-2 Async PSO）· [`avatar-animation-ux.md`](avatar-animation-ux.md) · [`avatar-import-modular-avatar-resonite.md`](avatar-import-modular-avatar-resonite.md) · [`../../0_doc/architecture/overview.md`](../../0_doc/architecture/overview.md)
* **目的**: 現状の単色シェーダー（`client/app/src/shader.wgsl`）と最小 Inspector から、**ライティング（`FrameLights`）・標準 PBS・lilToon 相当 Toon・データ駆動 Inspector・Dual-AST Shader IR** へ破綻なく進めるための設計地図と段階を固定する

---

## 1. ライティングの基礎地図（光・影・焼き込みの役割分担）

VR（両眼描画・90〜120Hz）かつマルチプラットフォーム（Windows / WebGPU / Quest）で「軽くて綺麗（特にアバターが映える）」を両立するには、**すべての光をリアルタイム計算しない**のが鉄則になる。

### 1.1 光の 4 種とコスト感

| 種別 | 役割 | 実行時コスト（影なし） | 備考 |
|:---|:---|:---|:---|
| **Ambient（環境光 / Skybox IBL）** | 影の中が真っ黒にならないよう全方向から包む光 | **極小**（定数 / SH9 / Cubemap 1回） | 単色 → 空/地グラデーション（Hemisphere）→ 環境マップ（IBL / SH）の順でリッチ化 |
| **Directional（平行光源）** | 太陽・月など無限遠からの一方向光 | **極小**（全ピクセルで方向が一定） | ワールドの主光源。影を付ける最優先候補 |
| **Point（点光源）** | 電球・ランタンなど全方向に減衰する光 | **小〜中**（ライト数に比例） | `range`（到達半径）で打ち切り、多灯時は空間分割（Clustered）で間引く |
| **Spot（スポットライト）** | 懐中電灯・舞台照明など円錐状に照らす光 | **小〜中**（Point＋角度減衰） | `inner_cone` / `outer_cone` でエッジを柔らかくする |

### 1.2 なぜ「影（Shadow）」は重くなるのか

影なしのライトはピクセルシェーダーの算術計算だけで済むが、**リアルタイム影は「ライトの視点からシーンをもう 1 回 GPU で描き直す（シャドウマップ生成）」必要がある**。

- **Directional の影**: 広いワールドを 1 枚で描くと近くがギザギザになるため、距離別に 2〜4 枚描く（**CSM: Cascaded Shadow Maps**）。
- **Spot の影**: ライト 1 灯につき 1 回の追加描画。
- **Point の影**: 全方向（6 面キューブ）なので **1 灯で最大 6 回分の追加描画**になり、VR では最も重い。

したがって、**「ライトを置いたら全部自動でリアルタイム影を出す」設計は避け、影は厳格な予算制にする**のが定石になる。

### 1.3 なぜ「焼き込み（Bake）」が重要なのか

リアルタイム光は基本「光源 → 物体（1 回目）」の直接光しか計算できない。壁や床の跳ね返り（間接光・GI）や大量の静的ライトを毎フレーム計算すると破綻するため、**動かない光は事前にテクスチャやプローブへ焼いておき、実行時は読むだけ**にする。

| 焼き込み資産 | 対象 | 実行時の効果 |
|:---|:---|:---|
| **Lightmap（UV2 テクスチャ）** | 動かないワールド地形・建物 | 大量のライトと柔らかい間接光・影を「テクスチャ 1 回参照」のコストで描画できる |
| **Light Probe（球面調和 SH9）** | **動くアバター・掴める小物** | 空間上の各点に「上下左右から来る光の平均」を焼いておき、移動するアバターを周囲の明るさ・色味へ自然に馴染ませる（**lilToon の見栄えに直結**） |
| **Reflection Probe（Cubemap）** | 金属・水面・瞳・髪ハイライト | 周囲の景色の映り込みを事前撮影して貼る（PBS の金属表現・Toon のハイライト両方に効く） |

### 1.4 最初から守るべき鉄則：リニア色空間とトーンマッピング

- テクスチャ（BaseColor 等）は sRGB で保存されているが、**光の足し算・乗算は必ず Linear 空間**で行う（sRGB のまま足すと暗部が潰れ、肌やグラデーションが濁る）。
- ライティング結果（HDR）を最後に **Tone Mapping（ACES / AgX 等）＋ sRGB 出力**へ通す。
- これを Step 0 で入れておくと、後から PBS と lilToon の色合わせで地獄を見ない。

---

## 2. Resonite / Unity / Blender・glTF から取り入れるもの

| 参考元 | 取り入れる考え方 | 当面やらないこと |
|:---|:---|:---|
| **Unity（URP / VRChat 文化）** | ・Light のモード分離（`Realtime` / `Mixed` / `Baked`）<br>・主 Directional 1 灯の CSM を基本とし、Point/Spot の動的影は厳格な上限＋距離フェード<br>・**Light Probe（SH）＋ Reflection Probe** で動的アバターを静的ワールドへ馴染ませる（lilToon の前提環境）<br>・オフラインで焼いてランタイムは読むだけ | ・Unity 独自 HLSL / Built-in RP の互換<br>・VRChat 全シェーダーの自動変換 |
| **Resonite** | ・ライトや環境設定も通常の Entity（Slot）に付く Component として扱い、**Inspector で色・強度・範囲・角度・影 ON/OFF をそのままリアルタイム共同編集**できる体験<br>・マテリアルもデータ駆動プロパティとして Inspector から即調整 | ・全 Component を毎フレーム文字列フォーマットする CPU 負荷（Alchemy は Spatial Lens / Zero-String を維持） |
| **Blender / glTF 2.0** | ・`KHR_lights_punctual`（Directional / Point / Spot・物理単位・cone angle）と標準 PBR（Metallic-Roughness / Normal / Occlusion / Emissive）をインポート基準に揃える<br>・**焼き込みはまず Blender 等で焼いた Lightmap / 環境マップを取り込んで表示する**（ベーカー自作より先） | ・Blender の全ノードツリーの完全再現 |

---

## 3. Alchemy アーキテクチャへの置き場（層と境界）

```mermaid
flowchart LR
    classDef store fill:#4e2a8e,stroke:#d0bfff,stroke-width:2px,color:#fff
    classDef cpu fill:#b7410e,stroke:#ffd8a8,stroke-width:2px,color:#fff
    classDef gpu fill:#1b4332,stroke:#74c69d,stroke-width:2px,color:#fff
    classDef shader fill:#800f2f,stroke:#ff8fa3,stroke-width:2px,color:#fff

    subgraph Authoring["1. 定義・編集層（Scene Store / Inspector）"]
        Schema["Property Schema<br/>(Light / WorldLighting / Material)"]:::store
        Inspector["Spatial Lens Inspector<br/>(自動生成 UI + scrub / Commit)"]:::store
        DualAST["Dual-AST Shader IR<br/>(Node ⇄ WGSL テキスト)"]:::shader
    end

    subgraph RuntimeCPU["2. クライアント CPU（フレーム準備）"]
        PackLights["FrameLights パッカ<br/>(Entity TRS + Light Prop → SoA)"]:::cpu
        AsyncPSO["Async PSO Builder (E1-2)<br/>(naga 検証 + 裏ビルド + フォールバック)"]:::cpu
    end

    subgraph RuntimeGPU["3. クライアント GPU（wgpu）"]
        LightBuf["Storage/Uniform Buffer<br/>(Ambient/SH + Dir + Point/Spot + Shadow)"]:::gpu
        PbsOrToon["WGSL Pipeline<br/>(標準 PBS / 標準 Toon / Dual-AST 生成)"]:::gpu
    end

    Inspector --> Schema
    Schema --> PackLights
    PackLights --> LightBuf
    DualAST --> AsyncPSO --> PbsOrToon
    LightBuf --> PbsOrToon
```

### 3.1 各層の責務（混ぜない）

| 層 | 置くもの | 置かないもの |
|:---|:---|:---|
| **Scene Store（永続・CRDT）** | `Light`・`WorldLighting`（Ambient/Skybox）・`Material` の型付きプロパティ（`PropValue`）と **Property Schema**。既存の `…/scrub`（揮発）＋ `x00f4`（離し Commit）を流用 | 毎フレームのシャドウ行列・GPU バッファ実体・コンパイル済み PSO |
| **`RenderFrame`（ホスト配信）** | ライトが付いた Entity の **TRS のみ**（既存のまま。動くライトも通常 Entity として同期） | ライトの色・強度・SH 配列・マテリアル値（静的/編集プロパティは Scene Store 側） |
| **Client CPU（描画準備）** | ライブ `EpochSheet` の位置・回転と Scene Store の Light プロパティを束ね、毎フレーム **ゼロアロケーションの SoA バッファ（`FrameLights`）** へ詰めて GPU へ転送 | 物理権威ロジック |
| **Shader / Material 契約** | ・**構造（AST → WGSL → PSO）** と **値（Uniform / Texture 参照）** を厳密に分離<br>・スライダー操作では PSO を再ビルドしない（Uniform 更新のみ） | 未検証ユーザー WGSL のメインスレッド同期コンパイル（必ず `naga` 検証＋E1-2 非同期ビルド） |

### 3.2 `FrameLights` GPU 契約（PBS と lilToon の共通インターフェース）

PBS と lilToon（および将来の Dual-AST カスタムシェーダー）が **同じライト環境をそのまま読める** よう、GPU 側の入力契約を 1 本に統一する。

- **グローバル環境 (`WorldLightsUniform`)**:
  - `ambient_mode`（Flat / Hemisphere / Skybox IBL）
  - `ambient_sky_color`, `ambient_equator_color`, `ambient_ground_color`
  - 空間 SH 係数（またはエンティティ単位の補間済み SH9：Light Probe 用）
  - 主 `DirectionalLight`（方向・色・強度・影パラメータ）
- **ローカル光源配列 (`PunctualLights` StorageBuffer)**:
  - `PointLight` / `SpotLight` を共通の固定長 `#[repr(C)]` 構造体配列（`kind`, `position`, `range`, `color_intensity`, `direction`, `inner_cos`, `outer_cos`, `shadow_index`）で格納
  - 初期は最大 N 灯（例: 16〜32 灯）を直接ループし、多灯対応時に **Clustered Forward（3D タイルごとのライトインデックス表）** へ同じ構造体のまま差し替える
- **影・焼き込みスロット**:
  - `shadow_atlas`（`texture_depth_2d_array`）＋ 影行列配列
  - `env_cubemap`（Reflection Probe / Skybox プリフィルタ）
  - メッシュ別 `lightmap`（UV2 がある場合のみ参照）

### 3.3 PBS と lilToon を両立するシェーダーモデル

- **PBS（PBR）系**: シェーダー本体は `SurfacePbr { base_color, metallic, roughness, normal, ao, emissive }` を計算して返し、共通の `eval_pbr_lighting(surface, frame_lights)` を呼ぶ。
- **lilToon（NPR）系**: 共通の `frame_lights`（主ライト・点/スポットライト・SH 環境光・影係数・視線・法線）を受け取り、Toon 固有の式（1 影 / 2 影 / 影色マスク・リムライト・MatCap・逆光・Emission・Outline 裏面押し出しパス・前髪/瞳の描画順やステンシル）を自前計算できる口（カスタムライティング出力）を最初から契約に含める。
- **Dual-AST への昇格**: 先に手書き WGSL で作った PBS / lilToon の各計算ブロック（`PbrLighting`, `ToonRamp`, `RimLight`, `MatCap`, `SampleTex2D` 等）をそのまま **Dual-AST の標準ノード群** に写像する。

---

## 4. 推奨の進め方（段階ロードマップ）

> 本線番号（F / L / T / G / E）とは共有せず、ここでは仮に **段 R0〜R5** と呼ぶ。実際に着手するときは 1 段（またはさらに細分化）＝ 1 Issue / 1 スライスで起票する。

| 段 | 内容 | 体感で何が良くなるか | ねらい・割り切り |
|:---|:---|:---|:---|
| **R0** | **描画土台＋リニア空間＋Inspector スキーマ器** | テクスチャ付きメッシュが正しい明るさで立体表示され、Inspector が Transform 以外の項目も出せるようになる | ・頂点属性に `Normal / Tangent / UV0`（将来 `UV1(Lightmap) / Joints / Weights` 拡張可）<br>・Linear 計算 → ToneMap → sRGB<br>・Inspector を `POS_X/Y/Z` ハードコードから「Property Schema 駆動（Float / Vec3 / Color / Bool）」へ拡張 |
| **R1** | **`FrameLights` 最小版（影なし）＋ 標準 PBS ＆ 標準 Toon 核** | Directional / Point / Spot / Ambient の光が効き、Inspector でライトやマテリアル（PBS / Toon）の色・影色・リムをリアルタイム調整できる | ・**最初は影なし**で一気に通す（初心者でも破綻せず、見た目と Inspector の確認が最速で回る）<br>・Directional 1 灯 + Point/Spot 上位 N 灯 + Ambient（単色＋空/地グラデ）<br>・標準 Toon は lilToon の核（主色・影色/境界・リム・MatCap・Emission・Outline パス）に絞る |
| **R2** | **影の最小導入（主 Directional 1 灯 CSM）＋ 品質設定** | 太陽光の影が地面やアバターに落ち、空間の接地感と立体感が出る | ・費用対効果が最大の Directional 1 灯のみ先行（1〜2 段 CSM、距離上限・PCF ソフト影）<br>・Settings に影プリセット（Off / Low / High）を最初から置く（Quest / 低スペック防衛） |
| **R3** | **焼き込み資産の「消費側」対応（Lightmap / LightProbe SH / ReflectionProbe）** | 重くならずにワールドが柔らかくなり、アバター（lilToon）と金属（PBS）が空間へ自然に馴染む | ・**ベーカーは自作しない**。Blender 等で焼いて glTF / CAS に入れた Lightmap（UV2）・SH9・環境 Cubemap をクライアントが読んで描画する側を先に作る |
| **R4** | **多灯スケーリング（Clustered Forward）＋ 選択的 Spot/Point 影** | ライブ会場や夜の街のようにライトが数十〜数百あるワールドでもフレームレートが落ちない | ・画面を 3D タイル分割して効くライトだけ評価（Forward+ / Clustered）<br>・Spot/Point の動的影は「合計最大 2〜4 灯まで」のシャドウアトラス枠で許可 |
| **R5** | **E1-2（非同期 PSO）＋ Dual-AST Shader IR → WGSL コンパイラ** | 標準 PBS / lilToon を Dual Editor で開いて改造・自作でき、他人のカスタムシェーダーでも VR が止まらない | ・R1〜R3 で固まった `FrameLights` と標準ブロックを Dual-AST 標準ノード化<br>・`naga` 静的検証・命令/ループ/サンプル数制限・裏スレッド PSO ビルド＋標準 PBS/Toon フォールバック |

### Inspector の充実とどう絡めるか

Inspector の中身を充実させる作業は、R0〜R1 と一緒に進めるのが最も効率が良い。

1. **R0 時点**: `Transform`（Position / Rotation / Scale / Enabled）と、汎用型ウィジェット（`Float` スクラブ、`Vec3`、`Color`、`Bool` トグル、`Enum` 選択）を **Property Schema 駆動** で描画する。
2. **R1 時点**: `Light` コンポーネント（種別・色・強度・Range・Spot 角度・影トグル）と `Material` コンポーネント（PBS / Toon の各パラメータ）を同じ Schema に載せるだけで、Inspector にそのまま編集 UI が生える。
3. **R5 時点**: Dual-AST シェーダーが宣言したカスタムパラメータも同じ Schema へ出力されるため、ユーザー自作シェーダーも自動的に Inspector で編集可能になる。

### R0〜R1 の詳細スライス分割（着手用）

1 スライス＝小さな 1 PR で検証・マージできるよう、現行コードベース（`client/app/src/mesh.rs`・`scene.rs`・`shader.wgsl`・`spatial_lens/extract.rs`・`protocol/src/lib.rs`）に即して R0〜R1 を以下 7 スライスに分割する。

| スライス | 対象ファイル（主） | やること | 保証・テスト |
|:---|:---|:---|:---|
| **R0-1** | `client/app/src/mesh.rs`, `scene.rs`, `shader.wgsl` | 頂点属性を `position / normal / tangent / uv0`（`#[repr(C)]`）へ拡張。GLB に法線が無い場合は面法線フォールバック、床・ボックス生成も法線/UV 付きにする。`shader.wgsl` でワールド法線を計算し、固定方向の仮ライティングで立体表示を確認 | `naga` による `shader.wgsl` 検証、法線あり/なし GLB の `CpuMesh` パーステスト、`MeshVertex` レイアウト検証 |
| **R0-2** | `client/app/src/mesh.rs`, `scene.rs`, `shader.wgsl` | Linear 計算 → ToneMap（ACES Filmic 等）→ sRGB 出力の契約を固定（`surface_format` の sRGB 有無を踏まえ二重ガンマ防止）。glTF `baseColorTexture`（`Rgba8UnormSrgb`）読み込み＋1×1 白デフォルトテクスチャを共通バインド | Linear↔sRGB / ToneMap 境界値テスト、テクスチャあり/なし GLB バインド切替テスト |
| **R0-3** | `client/app/src/spatial_lens/extract.rs`, `inspector_edit.rs` | `INSPECT_FIELD_POS_X/Y/Z` ハードコードを `PropertySchema` / `PropertyKind`（`Float / Vec3 / Color / Bool / Enum`）駆動へ置換。既存の Transform（Position 2D スクラブ＋Commit、Readiness 表示）を互換維持 | 既存 `extract.rs` / `inspector_edit.rs` 全テスト通過＋Schema レイアウト/バインディング単体テスト |
| **R1-1** | `client/app/src/lighting.rs`（新設）, `scene.rs`, `shader.wgsl` | `WorldLightsUniform`（Ambient＋主 Directional 1 灯）と `PunctualLight` 配列（Point/Spot 共通 `#[repr(C)]`、上限 N=16〜32、StorageBuffer）を定義。CPU 側ゼロアロケーションの `FrameLights` パッカを実装 | `#[repr(C)]` / WGSL アライメント整合テスト、ライト上限超過時の切り捨て・決定論テスト |
| **R1-2** | `client/app/src/shader.wgsl`, `scene.rs` | `MaterialPbsUniform` と `SurfacePbr` → `eval_pbr_lighting(surface, frame_lights)`（Cook-Torrance GGX + Lambert）を実装。パラメータ変更は Uniform 更新のみ（PSO 再ビルドなし） | `naga` 検証、`roughness=0` / `metallic=1` 等のゼロ除算・NaN 防衛テスト |
| **R1-3** | `client/app/src/shader_toon.wgsl`（新設）, `scene.rs` | 同じ `FrameLights` を読む `MaterialToonUniform`（主色・1影/境界・リム・MatCap・Emission・Outline）と Toon シェーダー＋裏面押し出し Outline パスを実装 | `naga` 検証、PBS と `FrameLights` バインドグループレイアウト共有の検証 |
| **R1-4** | `protocol/src/lib.rs`, `client/host-server/`, `client/app/src/spatial_lens/` | `Light` と `Material` を Scene Store / `EditSetField`（`edit_field_id` 拡張）へ載せ、R0-3 の `PropertySchema` へ登録して Inspector からリアルタイム編集・共同同期 | `edit_field_id` エンコード/デコード、ホスト側 `SetField` 適用＋クライアント反映テスト |

---

## 5. 保証する / しない（このメモの目標）

| 保証する（目標） | 保証しない（当面） |
|:---|:---|
| Directional / Point / Spot / Ambient（IBL/SH）を 1 本の `FrameLights` 契約に統一し、PBS と lilToon の両方が同じ環境光・光源を受けられること | リアルタイムレイトレーシング / Lumen 相当の動的 GI |
| 影とライト数に明示的な予算・品質スイッチを持ち、VR（90〜120Hz）と Quest を破綻させないこと | 全 Point/Spot ライトへの無制限リアルタイム影 |
| 焼き込み資産（Lightmap / SH / Cubemap）を外部ツールから持ち込んで軽量描画できること | 最初からの自前ライトマップベーカー実装（必要性が実測されてから後段で検討） |
| パラメータ変更は Uniform 更新のみで PSO 再ビルドを走らせず、シェーダー構造変更のみ非同期 PSO（E1-2）＋フォールバックでヒッチを防ぐこと | Untrusted な任意 WGSL の無制限実行（ループ上限・サンプル上限・`naga` 検証は必須） |
| Inspector がコンポーネント／マテリアルの Property Schema を読んで自動表示・共同編集できること | Unity HLSL / VRCPhysBone / 既存 lilToon `.shader` ファイルの直接読み込み互換 |

---

## 6. いま決めなくてよいこと（後回しでよい沼）

- ワールド内で直接 Lightmap を焼くクライアント内ベーカー（まず外部ツール焼き込みの消費側 R3 で十分）
- Deferred Rendering への全面移行（半透明・MSAA・VR・カスタム Toon シェーダーとの相性から、まずは **Forward → Clustered Forward** を第一候補とする）
- ボリュメトリックフォグ / SSR / 高度なポストプロセス群（まず Linear + ToneMap + 基本 Bloom 程度で十分）
- Dual-AST の完全な UI ノードエディタ体験（先に Shader IR テキスト → WGSL → 非同期 PSO を通し、ノード面は Dual Representation 規約どおり後から乗せる）
