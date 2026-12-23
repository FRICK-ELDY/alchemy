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

**届ける結果（体感 1 文）:** 未入室の「錬成の庭」で Dash を閉じて一人称で歩き回っているとき、共有ワールドと同じように視線レーザーを当てて右クリック（RMB）で結晶をレーザーグラブし、持ち運んで台座へ設置できる。

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| Dash を閉じた状態の「錬成の庭」で一人称探索（`look_captured`）中、視線レイによるレーザービームと先端カーソル（ホバー／グラブ）を庭カメラ座標系で描画できる | 共有ワールドの物理エンジン（`shared-sim`）・`MoveIntent`・`OwnedPrediction`・`SceneStore`・Zenoh への同期や永続化 |
| 右クリック（RMB）長押しで結晶をレーザーグラブし、視点移動・歩行に追従して持ち運び、台座付近または台座へ照準を合わせて離すことで橋を架けられる（橋の出現・完成・再クリック／リセットも従来どおり動作する） | 庭の地形（近島・遠島・橋足場）や装飾オブジェクトのグラブ・スケール変更・Context Radial・Dev Tool・Spatial Lens の有効化 |
| レーザーグラブ状態は `gateway_scene/` のクライアントローカル状態に閉じ、共有ワールドの `held_grab`・`MoveIntent`・`host-server`・共有 Entity へ一切接続しない（ネットワーク・共有 Entity ゼロを維持） | XR での庭レーザーグラブ（[s-995](s-995-xr-garden.md) で両手レイ操作として対応済み） |
| Welcome（Dash 開）時および未キャプチャ時の既存操作（左クリック／ドラッグ／キーボード）を壊さず、`Esc`・Dash 再オープン・フォーカス喪失・入室（Join / Host）・Leave・ログアウト時に庭のレーザーグラブ状態を確実に解放し、貼り付きやワールド側への漏れを起こさない | 共有ワールド側のレーザーグラブ仕様（ホストレジェクトや Scene Store Commit 等）の移植 |

## 設計メモ

- **入力経路と優先順位**:
  - `winit_handler/pointer.rs` の `handle_mouse_right` 内の `garden_exploration_active()` 分岐で、`look_captured` 中は庭ローカルのレーザーグラブへルーティングする。非キャプチャ時は従来どおり `grab_down = false` で無視し、共有ワールドの `grab_down` / `update_grab_hold` へは流さない。
  - Welcome（Dash 開）時や未キャプチャ時の左クリック／ドラッグ／キーボード操作（`GardenInputGate`）は従来どおり維持する。
- **現行ゲートとの調停（実装時の衝突点）**:
  - 現行の `GardenInputGate::allows_interaction()`（`gateway_scene/state.rs`）は `!context_radial_or_look_captured`（= `look_captured == false`）を要求するため、`look_captured` 中は庭入力が無効になる。レーザーグラブ経路では、この句を「Context Radial のみ遮断」に分離し、`look_captured` を許容する専用のゲート判定（モーダル・テキスト入力・IME・警告・Dash 開は引き続き遮断）を用意する。
  - `winit_handler/garden_input.rs` の `build_garden_frame_input()` は `allows_interaction()` が偽のとき `garden.clear_transient()` を呼び、`tick()` を止める。レーザーグラブ中（`look_captured` かつ一人称探索）はこの分岐で保持状態を消さないよう、`clear_transient()` を抑止し、`tick()` を継続させる。
- **レーザー表示の扱い**:
  - `app_frame/look_cursor.rs` の `desktop_laser_draw()` は現在 `garden_exploration_active()` で `None` を返す。庭では共有ワールドと同じく `ui.state.laser.show_lasers_in_desktop_mode` の設定に従い、設定 ON のときだけ庭のレーザーを描画する（OFF のときは描画しない）。庭の視線レイを `resolve_garden_desktop_laser_draw` に渡す経路を追加し、共有ワールドの `held_grab` / world hit 経路には庭の結果を混ぜない。
- **庭ローカルの視線レイ判定とグラブ状態**:
  - `GardenLocomotionState` の一人称カメラ（`eye_position`・`yaw`/`pitch`）から庭空間の視線レイを構築し、既存の `gateway_scene/hit_test.rs`（結晶・台座のレイ判定およびドラッグ平面投影）を再利用する。
  - RMB 押下開始で結晶を掴み、保持中は視線レイに追従して `drag_world_pos` を更新（台座ヒット時は台座上へスナップし `pedestal_hovered` を立てる）、RMB 解放時に台座上なら `place_crystal_on_pedestal`、それ以外なら元のフェーズへ戻す。
  - 橋の建築中／完成状態で結晶を RMB 押下した場合は `reset_to_idle` で可逆リセットできる（または既存のクリック・リセット挙動と揃える）。
- **レーザービーム描画**:
  - `DesktopGpu::render` で `drew_garden == true` かつ一人称探索（`look_captured`）中のとき、庭カメラの `view_proj` と視線レイを使って `LaserBeamOverlay` を描画する（結晶ホバー／グラブ中・台座ホバー中・空中照準で先端位置とカーソル種別を切り替える）。
- **境界リセット**:
  - `Esc` による look-capture 解除、Dash オープン、ウィンドウフォーカス喪失、`GardenHandoffEffect`（Join / Host / Leave / Logout / Shutdown）で庭のレーザーグラブ状態を即座にキャンセル・解放する。

## 完了条件

- [x] `gateway_scene/` に一人称視線レイによる結晶ホバー・RMB レーザーグラブ（開始・追従・台座設置・キャンセル・リセット）の状態遷移を追加し、ユニットテストで固定する
- [x] Desktop 入力経路（`client/app/src/surface/desktop/winit_handler/`）で、庭の一人称探索（`garden_exploration_active() && look_captured`）中に RMB で結晶をレーザーグラブでき、共有ワールドの `held_grab` / `MoveIntent` へ漏れないことをテストで固定する
- [x] Desktop 描画経路（`client/app/src/surface/desktop/grab_laser/`・`gpu/renderer.rs`・`winit_handler/redraw.rs`）で、庭の一人称探索中に庭カメラの `view_proj` に整合したレーザービームと先端カーソルが描画される
- [x] Welcome（Dash 開）時・未キャプチャ時の既存操作（クリック／ドラッグ／キーボード）および `Esc`・Dash 再オープン・フォーカス喪失・入室（Join / Host）・Leave 時のクリーンな解放をテストで固定する
- [x] 庭由来の HTTP / Zenoh / Intent / host 起動 / 共有 Entity がゼロであることを既存テスト含め維持する
- [x] [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md) を同一 PR で更新する
- [x] 変更ファイルが 500 行以下ルールを満たし、`cargo fmt`・`clippy --all-targets -D warnings`・関連テストが通る。完了 PR で `status: done`・`Closes #1034`

## 主変更境界

- `client/app/src/gateway_scene/`（一人称視線レイによるレーザーグラブ状態遷移・ヒット判定）
- `client/app/src/surface/desktop/winit_handler/`（`garden_input.rs`・`pointer.rs`・`redraw.rs`）
- `client/app/src/surface/desktop/grab_laser/`（庭レーザービームの解決）
- `client/app/src/surface/desktop/app_frame/look_cursor.rs`（`desktop_laser_draw()` の庭探索時の早期 `None` 返却の見直し）
- `client/app/src/surface/desktop/gpu/renderer.rs`（庭描画時のレーザーオーバーレイ `view_proj` 整合）
- `.workspace/0_doc/architecture/current/10_client_app.md`

← 前: [s-1027](s-1027-garden-locomotion.md) · 関連: [s-995](s-995-xr-garden.md)
