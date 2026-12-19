---
id: s-560
slug: xr-grip-only-grab
status: done
---

# s-560: XR グラブのグリップ専用化・立ち上がりエッジ開始・手別解放・Index 力センサー化

- **Issue**: [#560](https://github.com/FRICK-ELDY/alchemy/issues/560)
- **親ロードマップ**: [`../README.md`](../README.md) · [`../feel_edit_experience.md`](../feel_edit_experience.md)

## 背景と根本原因

XR モードでレーザーをオブジェクトに当てただけで意図せず Grab され、ダッシュメニューを開かないと解除できない不具合が発生していた。以下の 3 要因が重なっていた：

1. **Primary トリガー / `select` の混入**: `xr/core.rs` のワールド Grab 判定が `grip_down || select_down_for_ui` になっており、レーザー照射や UI 操作に使うトリガー・`select` を引いただけで Grab が開始・保持されていた。
2. **Valve Index の OpenXR バインディング**: `valve/index_controller` の `grab_action` が静電容量センサーの `/input/squeeze/value` にバインドされていたため、コントローラーを普通に保持しているだけで値が常時 `>= 0.7` となり、レーザーがオブジェクトに触れた瞬間に自動 Grab され、手を完全に開くかダッシュメニューを開くまで解除できなかった。
3. **レベル判定かつ左右 OR 結合**: `apply_grab_hold` が左右グリップを OR したレベル判定になっており、握りっぱなしでのレーザー通過やダッシュ閉直後に即誤グラブされ、掴んだ手を離しても反対の手が握られていれば解除されなかった。またワールドヒットとレーザー優先手が右手固定になっていた。

## 完了条件（Acceptance Criteria）

- [x] `valve/index_controller` の `grab_action` を `/user/hand/{left,right}/input/squeeze/force` に変更する（`oculus/touch_controller` は物理アナログボタンのため `/input/squeeze/value` を維持；OpenXR 仕様上 `/input/squeeze` を持たない `khr/simple_controller` での Grab は非保証とする）。
- [x] ワールド Grab は `input.grab`（コントローラーのグリップ）専用とし、`input.trigger`・`input.select` はダッシュ / Context Radial の UI 操作およびレーザー表示に分離する。
- [x] グリップ判定にヒステリシス（押下 `>= 0.5` / 解放 `< 0.3`、非有限値は `false`）と手別の立ち上がりエッジ判定を導入し、押しっぱなし通過やダッシュ・Context 開閉直後の誤グラブを防ぐ。
- [x] Grab 保持中は掴んだ手（`held.hand`）のグリップ解放で即座に解除し、反対の手の状態に引きずられない。左手・右手それぞれ独立してレーザー照射・ヒットハイライト・Grab できる。
- [x] `client` の単体テスト・`cargo fmt`・`cargo clippy`（通常 + `xr-emulator`）が全て通ること。
