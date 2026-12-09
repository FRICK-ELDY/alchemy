---
id: s-554
slug: xr-laser-bezier-and-tip-grab
status: done
area: [client]
surface: [vr]
depends_on: [x00f5, x0120]
---

# s-554 — XR レーザーの二次ベジェ曲線描画と先端基準グラブ・終点ロック

> 対応 Issue: [#554](https://github.com/FRICK-ELDY/alchemy/issues/554)

**届ける結果（体感 1 文）:** XR でオブジェクトをレーザーで掴んで手首を振ると、レーザーが銃口の生の向きから掴み点・スムージング先端へ向かって釣り竿のようにしなり、その先端の動きに沿ってオブジェクトが滑らかに追従する。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| XR Grab 中の目標座標をレーザー先端（`aim_pos + smoothed_dir * grab_distance`）基準で送り、手首の回転だけでオブジェクトが追従する | プロトコル変更・ホスト側の回転追従（平行移動ターゲットのみ） |
| Grab 中は掴んだオブジェクトの現在表示ポーズ上のアンカー点をレーザー終点にロックし、手を振っても外れない（Context Radial 開時は Grab 目標座標を凍結・Save 完了で解放） | Grip/Trigger しきい値・L0 Primary ゲート条件の変更（ただしワールド Grab 継続中は可視化）；XR クライアント側のホスト Grab 拒否検知（`owned_prediction` 連携） |
| 銃口（生向き）→制御点→終点（スムージング着弾点／Grab アンカー点）の二次ベジェ曲線を OpenXR・XR エミュレータ双方でゼロアロケーション描画する | Settings のデフォルト SmoothSpeed 変更・プリセット追加（[#555](https://github.com/FRICK-ELDY/alchemy/issues/555)） |
| `raw_dir` と終点が一致するときは直線、ズレると滑らかにしなる（退化ケースでも NaN/Inf を出さない） | XR UI Stickiness / Press-Lock・Cursor 倍率・ShowInDesktop 描画（[#556](https://github.com/FRICK-ELDY/alchemy/issues/556)） |

## 完了条件

- [x] `spatial_lens::laser` に二次ベジェ制御点・評価関数（`QuadraticBezier3`）と単体テストがある
- [x] `XrFrameCore` が Grab 距離とオブジェクトアンカー（`HeldGrabState`）を保持し、レーザー先端基準の `aim_x/y/z` 送信と終点ロックを行う
- [x] `XrOverlays` が OpenXR / XR エミュレータ双方で二次ベジェ曲線レーザーを事前確保バッファで描画する
- [x] 関連単体テスト・`cargo clippy -- -D warnings`・`cargo fmt` がすべて通る
- [x] [client.md](../../../0_doc/architecture/client.md) の XR レーザー／Grab 保証行を更新した
