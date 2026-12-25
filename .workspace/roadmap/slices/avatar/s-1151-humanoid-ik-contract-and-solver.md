---
id: s-1151
slug: humanoid-ik-contract-and-solver
status: planned
area: [shared-sim, app, docs]
surface: [desktop, vr]
depends_on: [s-1149, s-1150, s-1111]
---

# s-1151 — Humanoid IK 契約（SoA 入出力・安全予算）と Desktop / VR 3点・Full-Body IK ソルバ（GPT6.3 Astra 委譲境界）

> 対応 Issue: [#1151](https://github.com/FRICK-ELDY/alchemy/issues/1151)  
> 親計画: [avatar-foundation-plan.md](../../memo/avatar-foundation-plan.md) · 参照: [scene_store_sim_arena.md](../../scene_store_sim_arena.md) §4.3 · [s-1111](../world-editing/s-1111-avatar-rig-client-xpbd-wiring.md)

**届ける結果（体感 1 文）:** Desktop 操作・VR 3点トラッキング（頭＋両手）・Full-Body 追加トラッカーのすべてで、自アバターおよびリモートアバターの全身（背骨・腕・脚）が 30Hz 帯域を増やさずに自然に動き、揺れ物とも連動する。

---

## GPT6.3 Astra への設計・実装委譲方針

本スライスは **IK アルゴリズムの選定・チューニング判断を GPT6.3 Astra へ委ねる** 前提で、**「守るべきシステム契約（不変条件）」** と **「実装担当の裁量領域」** を厳密に分離する。

### 固定する契約（変更不可）

- **配置と安全性**: `client/shared-sim/src/avatar_ik/` に Pure Rust・`#![forbid(unsafe_code)]`・OS/時刻/描画非依存・新規外部クレートなしで実装する。
- **空間 `Slot` とワイヤ帯域の非汚染**: `SceneStore` / `SimArena` のスロットを一切消費せず、Zenoh 30Hz ワイヤへ 55 ボーン姿勢を配信しない。入力は既存同期アンカー（Root / Head / LeftHand / RightHand＋任意の少数フルボディトラッカー）に限定し、自アバター・リモートアバターともにクライアントローカルで IK を評価する。
- **SoA と定常 0 アロケーション**: 出力ポーズは固定長 55 種 Humanoid ボーンの SoA バッファ（`local_rotations: [Quat; HUMANOID_BONE_COUNT]`・`hips_local_pos: Vec3` 等、再利用スクラッチ渡し）とし、毎フレームのヒープ確保を禁止する。
- **fail-closed 検疫と計算予算**:
  - `NaN` / `±Inf` / 過大座標アンカー・ゼロ長または退化ボーン長・極端スケール・極端 `dt` に対してパニック・無限ループ・発散を起こさず、有限かつ単位長クォータニオン（`q.is_normalized()`）を保証する。
  - テレポート距離閾値超過時は歩行状態・スムージング履歴を安全スナップし、不自然な足引きずりやワープ残像を起こさない。
  - 1 アバターあたり反復回数にハード上限を設け、最大アクティブアバター数（`MAX_ACTIVE_AVATAR_RIGS` と整合）でのフレーム予算を守る。

### GPT6.3 Astra の裁量に委ねる設計領域

- **ソルバアルゴリズム選定**: 腕／脚の 2-Bone Analytical IK、背骨／首の解析的配分 vs FABRIK / CCD の選択とブレンド方針。
- **3点 VR 全身推定**: Head / Hands からの Pelvis（腰）位置・向き推定、しゃがみ／傾き／上半身ツイスト配分、肘・膝ポールベクトル推定（関節の逆折れ・フリップ防止）。
- **Full-Body 拡張（6点〜11点）**: 腰・両足・両肘・両膝・胸トラッカーが追加された際の優先ブレンドと未接続トラッカーへのフォールバック。
- **Desktop プロシージャルロコモーション**: 移動速度・旋回・ジャンプ／落下状態からの歩行サイクル・接地・上半身揺れ・視線追従（LookAt）の設計。
- **キャリブレーションと身長スケーリング**: ユーザー実身長／腕長とアバター骨格比率（`eye_height` / `arm_span`）の正規化方式。

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `client/shared-sim/src/avatar_ik/` に上記契約を満たす SoA 入出力型・Desktop / VR 3点 / 任意 Full-Body IK ソルバ・キャリブレーション・テレポートスナップ・安全検疫を実装する | `host-server` 60Hz tick での IK 実行や Zenoh 30Hz への全ボーン配信 |
| `client/app/src/scene/avatar_rig/`（または `scene/avatar/`）で自アバター（Desktop カメラ・移動速度 / XR Head・両手・ステージ床）およびリモート Presence アバターのアンカーから毎フレーム IK を駆動し、[s-1150](s-1150-gpu-skinned-mesh-and-blendshape-render.md) のスキニングパレットと既存 `avatar_rig`（`s-1111`）二次ボーンアンカーへ接続する | 特定 HMD ベンダー独自 SDK（OSC / Vive Tracker 固有ドライバ等）の直接組み込み（抽象トラッカーアンカー入力までを契約とする） |
| 全出力ボーン姿勢が有限・正規化済みであり、退化入力・敵対的リモート座標・瞬間移動でもクラッシュや視覚発散を起こさないことを自動テストで固定する | 地形メッシュ全三角形への厳密なミリ単位フットコンタクト物理シミュレーション（初版は床高さ／簡易レイ範囲） |

---

## 完了条件

- [ ] `client/shared-sim/src/avatar_ik/`（`#![forbid(unsafe_code)]`・二層分割・各ファイル 500 行以下）に SoA 入出力型・Desktop 歩行／視線 IK・VR 3点 IK・任意 Full-Body 追加アンカー対応・キャリブレーションが実装されている
- [ ] 単体・プロパティテストで ① 全 55 ボーン出力の有限性・正規化クォータニオン保証 ② 到達不能ターゲットでの安定クランプ ③ 肘／膝の逆折れ・急激フリップ抑止 ④ `NaN`/`Inf`・ゼロ長ボーン・テレポート時の fail-closed 安全性 ⑤ 1 アバターあたり反復上限遵守を固定している
- [ ] `client/app` の Desktop / OpenXR / XR Emulator 共通フレーム更新で自アバター・リモートアバター双方が IK 駆動され、[s-1150](s-1150-gpu-skinned-mesh-and-blendshape-render.md) スキニングパレットおよび `avatar_rig` 二次ボーンへ定常 0 アロケーションで接続されている
- [ ] `SceneStore` / `SimArena` の `Slot` 数と Zenoh 30Hz 帯域が増加しないことをテストで確認している
- [ ] `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test -p alchemy-shared-sim` / `cargo test -p client` が緑
- [ ] [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md)・[`12_shared_sim.md`](../../../0_doc/architecture/current/12_shared_sim.md) をコードと同一 PR で更新する

---

## 主変更境界

- `client/shared-sim/src/avatar_ik/`（新設: `mod.rs`・契約型・ソルバ・ロコモーション・テスト）
- `client/app/src/scene/avatar_rig/` · `client/app/src/scene/gpu/frame_sync.rs`
- `client/app/src/surface/xr/core/frame/step.rs` · `client/app/src/surface/desktop/`（アンカー抽出接続）
- [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md) · [`12_shared_sim.md`](../../../0_doc/architecture/current/12_shared_sim.md)

← [親計画](../../memo/avatar-foundation-plan.md) · [前: s-1150](s-1150-gpu-skinned-mesh-and-blendshape-render.md) · [次: s-1152](s-1152-avatar-lip-sync-and-expression-runtime.md)
