---
id: s-1034
slug: garden-laser-grab
status: done
area: [client, docs]
surface: [desktop]
depends_on: [s-1027]
---

# s-1034 — 錬成の庭でレーザーグラブできるようにする（garden-laser-grab）

> 対応 Issue: [#1034](https://github.com/FRICK-ELDY/alchemy/issues/1034)

**届ける結果（体感 1 文）:** 未入室の「錬成の庭」で Dash を閉じた一人称探索モードのとき、共有ワールドと同じように視線レーザーが表示され、右クリック（RMB）で結晶をレーザーグラブして歩きながら持ち運び・台座へ設置できる。

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| Dash を閉じた「錬成の庭」で `look_captured`（視点ロック）かつ `show_lasers_in_desktop_mode` が有効なとき、庭の一人称カメラ（`GardenCameraSpec::FirstPerson`）と一致した 3D 視線レーザーと先端カーソル（Open Air / 結晶ホバー・掴み / 台座ホバー）を描画する | 共有ワールドのオブジェクトスケール（Shift+wheel）・回転（`E`+マウス）・peer リース・物理演算（`shared-sim`） |
| 右クリック（RMB）ホールドで結晶をレーザーグラブして視線・歩行に追従させて持ち運び（ホイールで保持距離調整可）、台座付近／台座狙いで離すと設置して橋が完成し、設置済み結晶の RMB で可逆リセットできる | 共有ワールドの `held_grab`・`MoveIntent`・`SceneStore`・Zenoh・`host-server` への接続や同期・永続化 |
| `GardenInputGate` で 2D ポインタ／キーボード許可（`allows_interaction`）と一人称レーザーグラブ許可（`allows_laser_grab`）を分離管理し、Dash・モーダル・テキスト入力／IME・警告・Context Radial を常に優先する | XR での庭移動や XR レーザー仕様の変更（[s-995](s-995-xr-garden.md) で完了済み） |
| `Esc`・Dash 開・look-capture 解除・フォーカス喪失・リサイズ／最小化・ハンドオフ（Join / Host / Leave / Logout / 終了）時に掴みを確実に解放し、Welcome の 2D 結晶操作を壊さない | 庭探索中の共有ワールド用ツール・Spatial Lens・Context Radial・音声送信の有効化 |

## 設計メモ

- **単一の視線レイと投影行列（SSoT）**:
  - `gateway_scene/camera.rs` に `first_person_forward(yaw, pitch)` を切り出し、`garden_view_proj_for_camera` と `GardenLocomotionState::look_ray` で共有する。
  - `DesktopGpu::render` では `drew_garden` が `true` のときに `garden_view_proj_for_camera(aspect, garden.camera)` の `view_proj` で `LaserBeamOverlay` を描画し、庭メッシュの深度とレーザー先端位置を一致させる。
- **クライアントローカルのレーザーグラブ状態機械**:
  - `gateway_scene/laser_grab.rs` に `GardenLaserGrabController` と `GardenLaserFeedback` を新設し、既存の 3D ヒット判定（`ray_hit_crystal_garden_space` / `ray_hit_pedestal_garden_space`）を再利用する。
  - `GardenInputGate` の `context_radial_open` と `look_captured` を分離し、`allows_laser_grab()` が有効な間も `GardenInteractionState::tick` による橋構築が進行するようにする。
  - `GardenLaserGrabController::cancel` は未グラブ時は冪等 no-op とし、Welcome 画面の 2D ポインタ操作やキーボードフォーカスへ干渉しない。

## 完了条件

- [x] `gateway_scene/laser_grab.rs` に一人称 3D レーザーグラブ制御（ホバー・RMB グラブ・歩行追従・ホイール距離調整・台座スナップ設置・可逆リセット・fail-closed キャンセル）を追加し、`GardenInputGate` で `allows_laser_grab` と `allows_interaction` を分離管理する
- [x] Desktop 入力・描画経路（`pointer.rs`・`garden_input.rs`・`look_cursor.rs`・`grab_laser/laser.rs`・`gpu/renderer.rs`・`keyboard.rs`・`lifecycle.rs`・`redraw.rs`）で、庭探索モード中に視線レーザー表示と RMB レーザーグラブが動作し、`Esc` / Dash 開 / フォーカス喪失 / ハンドオフで掴み残りゼロを保証する
- [x] 庭由来の共有 `held_grab`・`MoveIntent`・HTTP・Zenoh・共有 Entity がゼロであること、および Welcome の 2D 結晶操作が壊れていないことをテストで固定する
- [x] [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md) を同一 PR で更新する
- [x] 変更ファイルが 500 行以下ルールを満たし、`cargo fmt`・`clippy --all-targets -D warnings`・関連テストが通る。完了 PR で `status: done`・`Closes #1034`

## 主変更境界

- `client/app/src/gateway_scene/`（`laser_grab.rs`・`laser_grab_tests.rs`・`camera.rs`・`locomotion.rs`・`state.rs`・`mod.rs`）
- `client/app/src/surface/desktop/`（`winit_handler/{garden_input,pointer,keyboard,lifecycle,redraw}.rs`・`app_frame/look_cursor.rs`・`grab_laser/{laser,mod}.rs`・`gpu/renderer.rs`・`mod.rs`・`run.rs`）
- `.workspace/0_doc/architecture/current/10_client_app.md`

← 前: [s-1027](s-1027-garden-locomotion.md) · 関連: [s-995](s-995-xr-garden.md)
