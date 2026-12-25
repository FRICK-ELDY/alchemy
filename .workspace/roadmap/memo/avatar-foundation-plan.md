# Alchemy 設計計画 — アバター基盤（Modular Avatar コンバート・D&D 召喚＆着用・IK 委譲・永続復元：s-1148〜s-1157）

* **種別**: `memo/` 親設計計画・スライス分割（各スライスの仕様・完了条件・進捗の正本は [`../slices/avatar/`](../slices/avatar/)）
* **日付**: 2026-12-25
* **関連文書**: [`../../0_doc/architecture/current/05_assets_server.md`](../../0_doc/architecture/current/05_assets_server.md) · [`../../0_doc/architecture/current/07_protocol.md`](../../0_doc/architecture/current/07_protocol.md) · [`../../0_doc/architecture/current/09_client_workspace.md`](../../0_doc/architecture/current/09_client_workspace.md) · [`../../0_doc/architecture/current/10_client_app.md`](../../0_doc/architecture/current/10_client_app.md) · [`../../0_doc/architecture/current/11_host_server.md`](../../0_doc/architecture/current/11_host_server.md) · [`../../0_doc/architecture/current/12_shared_sim.md`](../../0_doc/architecture/current/12_shared_sim.md) · [`../../0_doc/architecture/trust-boundary.md`](../../0_doc/architecture/trust-boundary.md) · [`../scene_store_sim_arena.md`](../scene_store_sim_arena.md) · [`avatar-interaction-xr-voice-plan.md`](avatar-interaction-xr-voice-plan.md) · [`asset-save-vcs-pipeline-plan.md`](asset-save-vcs-pipeline-plan.md)

---

## 1. 目指すユーザー体験と目標

1. **第一目標（VRChat / Modular Avatar 互換プレイ）**: [Modular Avatar](https://modular-avatar.nadena.dev/ja/docs/intro)（NDMF）で作成した VRChat 用アバターを Alchemy へ高再現度にコンバートし、lilToon・揺れ物・表情・全身モーション付きでそのままプレイできること。
2. **第二目標（5 拡張子 D&D による即時アバター化）**: `.glb` / `.gltf` / `.vrm` / `.fbx` / `.blend` を Alchemy の Desktop クライアント画面へドラッグ＆ドロップするだけで、アバター構成（Humanoid 骨格＋SkinnedMesh）であれば自動的にアバター化できること。
3. **目の前召喚 → トリガー → ラジアル着用と権利保護**:
   - ファイルを画面へドラッグ＆ドロップすると、アバターが自分の目の前に召喚される。
   - 目の前のアバターへトリガー操作するとラジアルメニューに **「着る (Wear) / キャンセル (Cancel)」** が表示され、「着る」を押すことで即座に着用する。
   - **着る権利がなければ着れない**: ドラッグ＆ドロップして召喚した所有者本人以外は着ることができない（UI 無効化＋`host-server` 側 fail-closed ACL の二重防御）。
4. **Drive 保存＆永続復元**:
   - 召喚・着用したアバターを Drive（インベントリ）へ保存しておくことで、いつでも取り出して召喚・着用できる。
   - 着用していたアバターは **`assets-server` アカウント紐づけを正本（SSoT）** として永続化され、**再起動時・ワールド移動時・別端末ログイン時にも同じアバターのまま** 復元される。

---

## 2. 既存基盤の棚卸しとギャップ

| 領域 | 既存基盤（`main` に実装済み） | 本計画で埋めるギャップ |
|:---|:---|:---|
| 二次ボーン揺れ物 | `shared-sim::avatar_rig`＋`client/app/src/scene/avatar_rig/`（`s-1111`：空間 `Slot` / 30Hz 非消費のクライアントローカル XPBD プール） | VRM SpringBone / VRC PhysBone からのメタデータ変換と、GPU スキニングボーンパレットへの合流 |
| マテリアル・テクスチャ・Submesh | `LilToonMaterial` 48 フィールド・9 バリアント（`s-1043`〜`s-1046`）、Unity lilToon / VRM MToon 自動マッパー（`s-1053`）、`Texture2D` 非同期フェッチ（`s-1102`）、1 メッシュ複数 Submesh（`s-1103`） | GPU リニアブレンドスキニング・BlendShape モーフの頂点シェーダー統合と一人称頭部マスク |
| Humanoid 骨格・IK | 同期アンカー（`user_root` / Desktop 目線 / XR 頭・両手）の抽出基盤（`s-1111`） | 55 種 Humanoid 骨格抽出・SoA IK 契約・Desktop / VR 3点・Full-Body IK ソルバ（**GPT6.3 Astra 委譲領域**） |
| 音声・表情 | `voice-bus` / `audio-core` の話者 RMS・ミュート・Safe Mode・パーソナルスペース遮断（`x0151` / `x0152`） | 追加帯域ゼロの音声連動リップシンク・自動瞬き・Expression / MA トグル駆動 |
| ラジアルメニュー・ACL | UIX 共有 `ContextRadialRoot`（`s-870` / `s-888` 本人限定 ACL）、`EDIT_SCOPE_OWNER_SUB` | `AvatarRoot` / `AvatarWearer` コンポーネント、所有者限定着用 ACL、アバター着用専用ラジアルモード |
| 保存・永続化 | `assets-server` CAS / `BlobGrant` / `SpawnTicket` / Drive `put_back`・`take_out`、`AssetsOperatorGate`（`s-1101`） | Desktop ファイル D&D 召喚、`assets-server` アカウント単位 `equipped_avatar` 永続 API、再起動・ワールド移動時自動復元 |
| VRC / MA・外部形式 | `s-1053` lilToon マッパー（Unity `.unitypackage` / NDMF 実行は非保証として境界分離済み） | Unity NDMF ビルド後 Alchemy エクスポーター（第 1 目標）、`.fbx` ネイティブ読込＋`.blend` ローカル Blender CLI 安全変換ブリッジ（第 2 目標） |

---

## 3. 全体アーキテクチャとデータフロー

```mermaid
flowchart TB
  subgraph importSources["アバター入力経路"]
    unityMa["Unity Modular Avatar / NDMF<br/>Alchemy Exporter (s-1156)"]
    dndNative["Desktop D&D ネイティブ<br/>.vrm / .glb / .gltf (s-1153)<br/>.fbx (s-1157)"]
    dndBlend["Desktop D&D 隔離ブリッジ<br/>.blend → ローカル Blender CLI (s-1157)"]
  end

  subgraph clientImport["クライアント検疫・召喚"]
    decode["Humanoid / SkinnedMesh / BlendShape<br/>lilToon・SpringBone 抽出 + AssetDecodeBudget (s-1149)"]
    upload["assets-server CAS / Drive 登録<br/>+ SpawnTicket 取得 (s-1153)"]
    summon["視線前方へ AvatarRoot 召喚<br/>AVATAR_OWNER_SUB = local_sub (s-1148 / s-1153)"]
  end

  subgraph wearFlow["着用・権限・永続化"]
    radial["トリガー → ラジアルメニュー<br/>着る / キャンセル (s-1154)"]
    acl["host-server 着用権 ACL 検証<br/>owner_sub 一致のみ許可 / fail-closed (s-1148 / s-1154)"]
    assetsProfile["assets-server アカウント永続化<br/>equipped_avatar + Drive 保存 (s-1155)"]
  end

  subgraph localRuntime["クライアントローカル実行（30Hz 帯域非膨張）"]
    ik["shared-sim::avatar_ik<br/>Humanoid IK · GPT6.3 Astra 委譲 (s-1151)"]
    rig["shared-sim::avatar_rig<br/>二次ボーン XPBD · 既存 s-1111"]
    expr["リップシンク / 瞬き / Expression (s-1152)"]
    gpu["GPU スキニング + BlendShape + LilToon/PBS (s-1150)"]
  end

  unityMa --> dndNative
  dndBlend --> decode
  dndNative --> decode
  decode --> upload --> summon --> radial --> acl
  acl --> assetsProfile
  assetsProfile -->|"再起動・ワールド移動・再入室時復元"| acl
  acl --> ik
  ik --> rig
  ik --> gpu
  rig --> gpu
  expr --> gpu
```

---

## 4. 依存関係とスライス一覧（1 PR = 1 スライス、計 10 スライス）

進捗の正本は各スライス文書の frontmatter `status` とし、本メモへ進捗を転記しない。

```mermaid
flowchart LR
  S1["s-1148 #1148<br/>Avatar コンポーネント & 着用権 ACL"]
  S2["s-1149 #1149<br/>VRM/GLB Humanoid・Skin デコーダ"]
  S3["s-1150 #1150<br/>GPU スキニング & BlendShape 描画"]
  S4["s-1151 #1151<br/>Humanoid IK 契約 & ソルバ<br/>(GPT6.3 Astra 委譲)"]
  S5["s-1152 #1152<br/>リップシンク & Expression 駆動"]
  S6["s-1153 #1153<br/>Desktop D&D 召喚 & アップロード"]
  S7["s-1154 #1154<br/>トリガー・着用ラジアル & ACL"]
  S8["s-1155 #1155<br/>Drive 保存 & assets-server 永続復元"]
  S9["s-1156 #1156<br/>Modular Avatar Unity NDMF Exporter"]
  S10["s-1157 #1157<br/>FBX ネイティブ & Blend ブリッジ"]

  S1 --> S6
  S1 --> S7
  S1 --> S8
  S2 --> S3
  S2 --> S4
  S2 --> S5
  S2 --> S6
  S2 --> S9
  S2 --> S10
  S3 --> S4
  S3 --> S5
  S3 --> S7
  S3 --> S9
  S4 --> S7
  S5 --> S9
  S6 --> S7
  S6 --> S9
  S6 --> S10
  S7 --> S8
```

| 順 | フェーズ | スライス | Issue | 目的 | 依存 |
|:---|:---|:---|:---|:---|:---|
| 1 | Phase 1 | [s-1148](../slices/avatar/s-1148-avatar-component-and-ownership-acl.md) | [#1148](https://github.com/FRICK-ELDY/alchemy/issues/1148) | アバター構成コンポーネント（`AvatarRoot`/`AvatarWearer`・`k = 46..47`）と所有者限定着用権 ACL・着用参照同期契約 | s-1104, s-1111 |
| 2 | Phase 1 | [s-1149](../slices/avatar/s-1149-vrm-glb-humanoid-skin-decoder.md) | [#1149](https://github.com/FRICK-ELDY/alchemy/issues/1149) | `.vrm`（0.x/1.0）・`.glb`・`.gltf` からの Humanoid 骨格・SkinnedMesh・BlendShape・SpringBone デコーダとアバター構成判定 | s-1053, s-1103 |
| 3 | Phase 1 | [s-1150](../slices/avatar/s-1150-gpu-skinned-mesh-and-blendshape-render.md) | [#1150](https://github.com/FRICK-ELDY/alchemy/issues/1150) | GPU リニアブレンドスキニング・BlendShape 表情描画・一人称頭部保護と `avatar_rig` 二次ボーン合流 | s-1149, s-1111 |
| 4 | Phase 2 | [s-1151](../slices/avatar/s-1151-humanoid-ik-contract-and-solver.md) | [#1151](https://github.com/FRICK-ELDY/alchemy/issues/1151) | Humanoid IK 契約（SoA 入出力・安全予算）と Desktop / VR 3点・Full-Body IK ソルバ（**GPT6.3 Astra 委譲境界**） | s-1149, s-1150, s-1111 |
| 5 | Phase 2 | [s-1152](../slices/avatar/s-1152-avatar-lip-sync-and-expression-runtime.md) | [#1152](https://github.com/FRICK-ELDY/alchemy/issues/1152) | 音声 RMS/Viseme リップシンク・自動瞬き・Expression（表情／MA トグル）クライアントローカル駆動 | s-1149, s-1150 |
| 6 | Phase 3 | [s-1153](../slices/avatar/s-1153-desktop-dnd-avatar-summon-and-upload.md) | [#1153](https://github.com/FRICK-ELDY/alchemy/issues/1153) | Desktop 画面へのファイル D&D（`glb`/`gltf`/`vrm`）→ アバター構成判定・`assets-server` 登録・目の前召喚 | s-1148, s-1149, s-1101, s-1102 |
| 7 | Phase 3 | [s-1154](../slices/avatar/s-1154-avatar-trigger-radial-wear-and-acl.md) | [#1154](https://github.com/FRICK-ELDY/alchemy/issues/1154) | 召喚アバターのトリガー操作→「着る / キャンセル」専用ラジアルメニューと所有者限定着用フロー | s-1148, s-1150, s-1151, s-1153 |
| 8 | Phase 3 | [s-1155](../slices/avatar/s-1155-avatar-drive-save-and-equipped-persistence.md) | [#1155](https://github.com/FRICK-ELDY/alchemy/issues/1155) | アバターの Drive 保存・再召喚および `assets-server` アカウント紐づけ着用中アバター永続復元 | s-1148, s-1154, s-1101, s-1104 |
| 9 | Phase 4 | [s-1156](../slices/avatar/s-1156-modular-avatar-unity-ndmf-exporter.md) | [#1156](https://github.com/FRICK-ELDY/alchemy/issues/1156) | Modular Avatar / NDMF 対応 Unity Alchemy アバターエクスポーター（第一目標：VRC アバター変換） | s-1149, s-1150, s-1152, s-1153 |
| 10 | Phase 5 | [s-1157](../slices/avatar/s-1157-dnd-fbx-native-and-blend-bridge.md) | [#1157](https://github.com/FRICK-ELDY/alchemy/issues/1157) | `.fbx` ネイティブ読込＋`.blend` ローカル Blender CLI 安全変換ブリッジによる D&D アバター化（第二目標補完） | s-1149, s-1153 |

---

## 5. 共通設計判断と制約

1. **変換・D&D ハイブリッド境界と成果物の一本化（`s-1149` / `s-1153` / `s-1156` / `s-1157`）**:
   - **第一目標（Modular Avatar / VRC）**: Unity 側の NDMF ビルド後フック（`tools/unity-alchemy-exporter/`）で衣装統合・ボーン結合・BlendShape・lilToon・PhysBone 処理済みの結果を単一 `.glb`/`.vrm`（＋`ALCHEMY_avatar` v1 拡張 JSON）へ書き出し、Alchemy へ D&D で持ち込む。MA / AAO 等サードパーティ NDMF プラグインへ高再現度に追従でき、クライアント側の攻撃面も最小化できる。
   - **第二目標（5 拡張子 D&D）**: `.glb` / `.gltf` / `.vrm` / `.fbx` はクライアント内ネイティブ直受け、`.blend` はローカル Blender CLI 隔離変換ブリッジ（`--disable-autoexec` / `--factory-startup` / タイムアウト / 出力上限 / 一時ファイル確実回収）で自動展開する。
   - すべての入力経路は最終的に **検証済みの正規化 GLB / VRM バイナリ** へ一本化してから `assets-server` CAS へ登録するため、受信側クライアントと `assets-server` が扱う形式を増やさず安全性を保つ。

2. **`assets-server` 正本による着用中アバター永続化（`s-1155`）**:
   - 着用中アバター参照の正本（SSoT）は `assets-server` のアカウント紐づけ API（`GET/PUT/DELETE /api/v1/profile/equipped_avatar`）とする。
   - サーバー側で対象 `drive_node_id` の所有権と全参照 `blake3` の `BlobGrant` を検証することで、未所有アバターへの改ざん着用を遮断しつつ、再起動・ワールド移動・別端末ログインすべてで同一アバターを一貫復元する。
   - クライアント側は `(operator_id, account_sub)` 分離キャッシュと `AssetsOperatorGate`（`s-1101`）・世代フェンスを徹底し、会員切替・ログアウト時の残留をゼロにする。

3. **空間 `Slot` と Zenoh 30Hz 帯域の非膨張（`s-1148` / `s-1150` / `s-1151` / `s-1152`）**:
   - [scene_store_sim_arena.md](../scene_store_sim_arena.md) §4.3 および `s-1111` の原則を維持し、Humanoid 55 ボーンや二次ボーン（100〜150 本）およびリップシンク重みは `SceneStore` / `SimArena` / 30Hz `FrameDelta` へ一切載せない。
   - 同期するのは着用アバター参照（`AvatarWearer`）と少数アンカー（Root / Head / Hands＋任意フルボディ）のみとし、IK・二次ボーン XPBD・リップシンク・GPU スキニングは各クライアントローカルで駆動する。

4. **Humanoid IK 層の GPT6.3 Astra 委譲方針（`s-1151`）**:
   - IK アルゴリズムの選定・調整（2-Bone Analytical / FABRIK / CCD、背骨・骨盤推定、肘・膝ポールベクトル、Desktop プロシージャル歩行・接地、VR 3点／6点キャリブレーション）は **GPT6.3 Astra の判断に委ねる**。
   - 一方で他スライスとの境界破損を防ぐため、`client/shared-sim/src/avatar_ik/` の不変条件（`#![forbid(unsafe_code)]`・`SceneStore` 非依存・SoA 55 ボーン出力・定常 0 アロケーション・非有限値／退化長／テレポート時の fail-closed 安全性・計算予算上限）はスライス契約として明文化し固定する。

5. **信頼境界・権利保護・fail-closed 原則（`s-1148` / `s-1153` / `s-1154` / `s-1155` / `s-1157`）**:
   - 召喚アバターの着用権は `AVATAR_OWNER_SUB == actor_sub` に拘束し、UI 側無効化だけでなく `host-server` 側でも強制検証する。
   - `AvatarRoot` / `AvatarWearer` の `alch://` URI は既存の所有権ロンダリング対策（`World.AssetUri` / `PlaceHashes` / `SpawnTicket` / `scene_contains_blob_blake3`）へ対称適用する。
   - すべての外部・ローカルファイル入力は `AssetDecodeBudget`・パストラバーサル拒否・マジックバイト検証・非有限値検疫を通過したもののみ受理する。

6. **ライセンス境界・新規依存承認・500 行二層分割**:
   - `protocol/` は `Apache-2.0`、`client/`・`assets-server/`・`world-server/`・`tools/unity-alchemy-exporter/` は `MPL-2.0` とし、Proprietary 検疫や `market-server`（BSL-1.1）課金ロジックを混入しない。
   - `s-1148`〜`s-1156` は新規外部 Rust / Elixir パッケージ追加なしを前提とする。`s-1157`（`.fbx` ネイティブ読込）で新規外部クレートを導入する場合は、着工前に `.cursor/rules/guardrails.mdc` に従い **人間の明示承認** を必須ゲートとする。
   - 全スライスで変更ファイル 500 行以下（二層分割：`check-pr-hygiene.sh`）を遵守し、実装 PR ごとに対応する `architecture/current/` と `trust-boundary.md` を同一 PR で更新する。

---

PR 時は [`pr-workflow.mdc`](../../../.cursor/rules/pr-workflow.mdc) / [`ship-feature`](../../../.cursor/skills/ship-feature/SKILL.md) に従う。進捗は各スライスの `status` のみ更新する。
