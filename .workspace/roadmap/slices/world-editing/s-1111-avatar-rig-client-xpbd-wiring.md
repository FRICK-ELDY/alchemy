---
id: s-1111
slug: avatar-rig-client-xpbd-wiring
status: planned
area: [shared-sim, app]
surface: [desktop, vr]
---

# s-1111 — `avatar_rig` 二次ボーン XPBD のクライアントローカル本配線（アンカー追従揺れ物駆動）

> 対応 Issue: [#1111](https://github.com/FRICK-ELDY/alchemy/issues/1111)  
> 親計画: [avatar-interaction-xr-voice-plan.md](../../memo/avatar-interaction-xr-voice-plan.md) · 参照: [scene_store_sim_arena.md](../../scene_store_sim_arena.md) §4.3 · [x00e8](../x00e8-avatar-rig-buffer-xpbd.md)

**届ける結果（体感 1 文）:** 空間 `Slot` や 30Hz 同期帯域を増やすことなく、自アバターおよびリモートアバターの髪・マント等の二次ボーン揺れ物が Desktop / XR 両方で同期アンカー（Root / Head / Hands）に追従して滑らかに揺れる。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `client/shared-sim/src/avatar_rig/` にアンカー瞬間移動時のワープ防止スナップ補助（`snap_to_anchors` 等）と固定サブステップ安全上限（`dt` クランプ・非有限値検疫）を追加し、`SceneStore` / `SimArena` 非依存・`#![forbid(unsafe_code)]` を維持する | `host-server` 60Hz tick への二次ボーン組み込み、および Zenoh 30Hz ワイヤでの二次ボーン配信 |
| `client/app` で自アバター＋リモート Presence アバターごとのローカル `AvatarRigBuffer` プール（最大アクティブアバター数・総ボーン数上限・退室／切断時即時解放）を管理し、同期済みアンカーポーズから毎フレーム XPBD を駆動する | VRM / glTF フルスキンドメッシュの GPU ボーンパレット生成や全身 IK UX の完成 |
| 駆動済み二次ボーン姿勢をローカル描画パス（検証用揺れ物チェイン描画＋将来のスキンドメッシュ出力ポート）へ接続し、Desktop / XR 両方で定常フレームのアロケーション増殖を起こさない | アバター同士の二次ボーン衝突や衣服セルフコリジョン、新規外部クレート追加 |

## 完了条件

1. `client/shared-sim/src/avatar_rig/` に瞬間移動／初回配置時の `snap_to_anchors`（全二次ボーンを親からの静止長位置へ配置し速度をゼロ初期化）と `dt` クランプ（上限例 `1/30 s`、非有限・負数 no-op）を実装し、`SceneStore` / `SimArena` の `Slot` が一切増えないことをユニットテストで確認する。
2. `client/app` にアバター別 `AvatarRigBuffer` 管理モジュール（責務ごとに 500 行以下へ分割）を追加し、自アバター・リモート Presence の Root / Head / LeftHand / RightHand アンカーから `AvatarAnchorWorld` を更新して毎フレーム `avatar_rig::step` を実行する。
3. アバター数上限・総ボーン数上限超過時の fail-closed スキップ（パニック・OOM なし）、異常座標（`NaN` / `Inf`）混入時の前回正常姿勢保持、距離閾値超過テレポート時のスナップリセット、および退室・接続切替時のプール完全解放をテストで固定する。
4. Desktop / XR 双方のフレーム更新パスから駆動結果を描画出力へ接続し、`cargo test -p alchemy-shared-sim` および `cargo test -p client`、`cargo clippy --all-targets -- -D warnings` が緑である。
5. [現行コード地図: shared-sim](../../../0_doc/architecture/current/12_shared_sim.md) と [client/app](../../../0_doc/architecture/current/10_client_app.md) を実コードへ同期する。

## 主変更境界

- `client/shared-sim/src/avatar_rig/{mod.rs,buffer.rs,xpbd_step.rs}`（`snap_to_anchors`・`dt` 安全クランプ・テスト）
- `client/app/src/scene/`（アバター揺れ物プール・Presence / 自アバターアンカー抽出・退室解放）
- `client/app/src/render_wgpu/`・`client/app/src/surface/xr/`（ローカル揺れ物描画接続）
- `.workspace/0_doc/architecture/current/{12_shared_sim.md,10_client_app.md}`

← [親計画](../../memo/avatar-interaction-xr-voice-plan.md) · [目次](../../README.md)
