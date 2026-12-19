---
id: s-562
slug: long-range-grab-distance-rotate
status: done
---

# s-562: 遠距離グラブ対応とグラブ中の距離調整・回転操作

- **Issue**: [#562](https://github.com/FRICK-ELDY/alchemy/issues/562)
- **親ロードマップ**: [`../README.md`](../README.md) · [`../feel_edit_experience.md`](../feel_edit_experience.md)

## 背景

- 従来の Grab 距離上限（`MAX_GRAB_HIT_DISTANCE = 5.0m`）が短く、Resonite のように遠方のオブジェクト（太陽・月のような遠距離オブジェクト）をレイキャストで掴んで操作できなかった。
- Grab 中にオブジェクトの距離を引き寄せ・押し出しする操作、および回転させる操作が XR・Desktop ともに未実装だった。

## 実装内容と完了条件（Acceptance Criteria）

- [x] **遠距離グラブ対応**:
  - `alchemy_shared_sim::MAX_GRAB_HIT_DISTANCE` を `10_000.0` m へ拡大（レイキャスト・host 開始距離ゲート・hold aim/offset クランプ・LBVH `SceneBounds::default()` の SSoT）。
  - `within_grab_start_distance` の距離二乗を `f64` 計算化しオーバーフローを防止。
  - 描画カメラの far plane（Desktop `scene.rs` / XR `xr/math.rs`）を `10_000.0` m へ拡大（Non-guarantee: Reversed-Z 非採用のため 1km+ の近接ジオメトリでは深度量子化による Z ファイティングが起き得る）。
  - XR の空振りレーザー長（`OPEN_AIR_LASER_LENGTH = 5.0` m）とヒット最大長（`MAX_HIT_DISTANCE`）を分離し、空振り時は見やすい 5m、ヒット時は遠方の当たり箇所まで伸びるようにした。
- [x] **XR Grab 中の距離・回転操作**（`client/app/src/surface/xr/core.rs`）:
  - 掴んでいる側の手のスティック Y（手前＝引き寄せ、奥＝押し出し）で対数スケール距離調整（`0.25m .. 10_000m`）。
  - 掴んでいる側の手のスティック X（右＝右回転、左＝左回転）でオブジェクトの yaw 回転。
  - `step()` 内で当フレームの Dash / Context / Grab 状態を確定してから `apply_locomotion` を実行し、掴み手のスティックを 0 フレーム遅延で移動・ターンから除外（反対の手で移動継続可）。
- [x] **Desktop Grab 中の距離・回転操作**（`client/app/src/surface/desktop/mod.rs`）:
  - Grab 保持は LMB / RMB とし、`look_captured` 中のマウスホイール下（マイナス）スクロールで引き寄せ・上（プラス）スクロールで押し出し（対数スケール）。
  - Grab 中に `E` キーを押しながらマウスを動かすとカメラ視点を固定したままオブジェクトを回転（左右＝ワールド Y 軸、上下＝カメラ右軸）し、ローカル予測＋host 権威の双方に反映。
- [x] **ワイヤ契約・host-server 権威回転同期**:
  - `InputEvent` に `grab_rot_{x,y,z,w}`（field 21..24；署名対象）を追加し、`PROTOCOL_PIN` を `alchemy-protocol/0.28.0-s562` へバンプ（`world-server` 設定・`demo_scene_seal.json`・`DemoSceneVector` 同期）。
  - `sim_capability::mask_intent` の `INTENT_GRAB` マスクと `host-server/src/finite.rs` の有限性・正規化検証を配線。
  - `host-server` の `apply_grab_with_rot` で `EpochXpbd` / `MvccXpbd` 両バックエンドに回転を反映・手放し後も維持（回転のみ変更時の MVCC wire dirty 出力もテスト確認）。
- [x] `protocol` / `shared-sim` / `host-server` / `client` の fmt・clippy・単体テストがすべて通ること。
