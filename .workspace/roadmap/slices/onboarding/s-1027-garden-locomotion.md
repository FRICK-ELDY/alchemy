---
id: s-1027
slug: garden-locomotion
status: planned
area: [client, docs]
surface: [desktop]
depends_on: [s-984]
---

# s-1027 — 錬成の庭でワールドと同じように移動できるようにする（garden-locomotion）

> 対応 Issue: [#1027](https://github.com/FRICK-ELDY/alchemy/issues/1027)

**届ける結果（体感 1 文）:** 未入室の「錬成の庭」で Dash を閉じているとき、ワールドと同じ WASD・マウスルック操作で島や完成した橋の上を自由に歩き回れる。

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| Dash を閉じた状態の「錬成の庭」で、ワールドと同じ操作（WASD 移動・`Z` 半速・マウスルック・クリックで視点ロック・`Esc` 等で解除）によりクライアントローカルに歩き回れる | 共有ワールドの物理エンジン（`shared-sim`）や他ユーザーへの位置同期・永続化 |
| 移動・視点状態は `gateway_scene/` のローカル状態に閉じ、共有 `user_root`・`SceneStore`・Zenoh・Intent・`host-server` へ一切接続しない（ネットワーク・共有 Entity ゼロを維持） | XR での庭移動（[s-995](s-995-xr-garden.md) または後続の XR スライスで扱う） |
| 近島・完成済み橋の足場・遠島の上を歩ける歩行可能領域（境界クランプまたは落下時リセット）を持ち、橋の進行状態と整合する | 庭からの共有ワールド用ツール・Grab・Context Radial・音声送信の有効化 |
| Welcome（Dash 開）時は従来の固定俯瞰カメラ（オフセンター NDC 補正）と結晶操作を維持し、Dash 再オープン・フォーカス喪失・入室（Join / Host）時に look-capture と移動入力を確実に解放する | F5 三人称アバター表示（庭はローカル一人称視点のみ） |

## 設計メモ

- **カメラモードの分離**:
  - Welcome（Dash 開）時: 従来の `GardenCamera::default()` ＋ `focus_ndc_offset` による固定俯瞰表示と結晶クリック／ドラッグ／キーボード操作をそのまま維持する。
  - 庭探索（Dash 閉）時: `gateway_scene/` に追加するローカル移動状態（位置・yaw/pitch）から `view` / `proj` を構築する。3D レイ判定も同じカメラ行列を参照する。
- **ワールドとの操作統一と境界**:
  - `WASD`・`Z` 半速・マウスルック感度／ピッチ制限・クリックでの look-capture 開始・`Esc` / Dash 開 / フォーカス喪失での look-capture 解除を共有ワールドの Desktop 操作に揃える。
  - 共有 `SharedState::look` や `user_root` とは独立に保ち、入室（Join / Host）時のハンドオフ（[s-984](s-984-garden-handoff.md)）で庭の移動状態・look-capture を確実に解放・リセットしてワールド側へ漏らさない。
- **歩行可能領域**:
  - 近島・出現済みの橋足場・遠島を歩行可能領域として扱い、橋が未完成の間は向こう岸へ渡れない（または橋完成後に遠島まで歩いて渡れる）体験にする。領域外へ出た場合はクランプまたは近島の初期位置へ戻す。

## 完了条件

- [ ] `gateway_scene/` に庭ローカルの移動・カメラ状態（位置・yaw/pitch・歩行可能領域・リセット）を追加し、Dash 閉時の描画およびレイ判定が移動後のカメラに追従する
- [ ] Desktop 入力経路（`client/app/src/surface/desktop/winit_handler/`）で、庭表示かつ Dash 閉のときにワールドと同じ WASD・`Z` 半速・マウスルック（look-capture 開始／`Esc`・Dash 開・フォーカス喪失での解除）が動作する
- [ ] Welcome 表示時の結晶操作（クリック／ドラッグ／キーボード）を壊さず、入室（Join / Host）および Leave 復帰時に庭の移動状態・look-capture がワールド側へ漏れないことをテストで固定する
- [ ] 庭由来の HTTP / Zenoh / Intent / host 起動 / 共有 Entity がゼロであることを既存テスト含め維持する
- [ ] [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md) を同一 PR で更新する
- [ ] 変更ファイルが 500 行以下ルールを満たし、`cargo fmt`・`clippy --all-targets -D warnings`・関連テストが通る。完了 PR で `status: done`・`Closes #1027`

## 主変更境界

- `client/app/src/gateway_scene/`（ローカル移動・カメラ・歩行可能領域）
- `client/app/src/surface/desktop/winit_handler/`（`garden_input.rs`・`keyboard.rs`・`pointer.rs`・`redraw.rs`）
- `client/app/src/surface/desktop/app_frame/look_cursor.rs`（庭での look-capture 調停）
- `.workspace/0_doc/architecture/current/10_client_app.md`

← 前: [s-984](s-984-garden-handoff.md) · 関連: [s-995](s-995-xr-garden.md)
