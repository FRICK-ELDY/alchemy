# アバター体験・インタラクション・XR パリティ・音声実測計画（s-1111〜s-1114）

**位置づけ:** 現行アーキテクチャの「空間・編集基盤」から、人が居て遊べるワールド体験へ厚みを足すための 4 本の縦スライス計画。  
**前提:** `client/shared-sim/src/avatar_rig/`（`x00e8`）、`dual_ast` / Formula 55 種（`s-1056`・`s-1057`・`s-1062`）、Desktop の Formula/Shader 2 フェーズ Apply・カタログサムネイル（`s-992`）、`x0154` 音声負荷 E2E スモーク（`performance-measurement-plan.md` §3.3）が `main` に存在する。

## 1. 背景と現状のギャップ

| 領域 | 現状（現行コード） | 足りないリンク |
|:---|:---|:---|
| アバター揺れ物 | `shared-sim::avatar_rig` に `AvatarRigBuffer` と XPBD `step` が単体実装済み（`host` / `client` 未配線） | `client/app` で自アバター／リモートアバターの同期済みアンカー（Root / Head / Hands）からローカル XPBD を毎フレーム駆動し描画へ接続する経路 |
| Formula トリガー | `FormulaOp` は `0..=54`（55 種）。トリガーは `OnButtonPress` / `OnTimer` / `OnGrabStart` / `OnGrabEnd` / `OnPulse` のみ | 物理接触（`OnContactEnter` / `OnContactExit`）とサーバー側視線判定（`OnGazeEnter` / `OnGazeExit`）のエッジ発火・DSL・`node_catalog`・handover 引き継ぎ |
| XR パリティ | Desktop `App::lens` は Formula/Shader 2 フェーズ Apply と `catalog_thumbnails` アトラスが配線済み。`surface/xr/` は未結線 | OpenXR `SpatialLensController` からの 2 フェーズ Apply 往復（Commit・診断還流）と `surface/xr/wgpu_session/` のサムネイルアトラス配線 |
| 音声負荷・遅延計測 | `.scripts/smoke-voice-load-e2e.sh` が dev ビルド（`cargo run`）で 30 参加者・5 発話 p95 11,269 ms を記録したが要因未切り分け | Release 比較・決定論的ロス／ジッタ注入・30Hz Frame 併走を含む再現計測ハーネスと構造化記録出力 |

## 2. スライス一覧と依存関係

| 順 | スライス | 主担当領域 | 依存 | 役割 |
|:---|:---|:---|:---|:---|
| 1 | [s-1111](../slices/world-editing/s-1111-avatar-rig-client-xpbd-wiring.md) | `world-editing` | — | `avatar_rig` 二次ボーン XPBD のクライアントローカル本配線（アンカー追従揺れ物駆動） |
| 2 | [s-1112](../slices/world-editing/s-1112-formula-contact-and-gaze-triggers.md) | `world-editing` | — | Formula の接触（`OnContactEnter`/`OnContactExit`）および視線（`OnGazeEnter`/`OnGazeExit`）トリガー追加 |
| 3 | [s-1113](../slices/world-editing/s-1113-xr-lens-two-phase-apply-and-thumbnails.md) | `world-editing` | — | XR パリティ補完（OpenXR Formula/Shader 2 フェーズ Apply とカタログサムネイルアトラス配線） |
| 4 | [s-1114](../slices/voice-safety/s-1114-voice-load-release-and-loss-harness.md) | `voice-safety` | — | 音声負荷・遅延・損失の実測ハーネス強化（Release 計測・ロス/ジッタ注入・Frame 併走再現） |

4 本はいずれも主変更境界が独立しており並列着手可能。進捗の正本は各スライス文書の frontmatter `status` とし、本メモへ転記しない。

## 3. 共通設計判断と制約

- **空間 `Slot` とローカル二次ボーンの厳格分離（`s-1111`）**: [scene_store_sim_arena.md](../scene_store_sim_arena.md) §4.3 に従い、二次ボーン（100–150 本/アバター）は `SceneStore` / `SimArena` / Zenoh 30Hz へ一切載せず、`client/app` ローカルの `AvatarRigBuffer` プールで駆動する。
- **サーバー側権威とゼロアロケーション（`s-1112`）**: 接触・視線エッジ判定はいずれも `host-server` 60Hz tick 側で保持する物理接触・参加者頭部ポーズから算出し、クライアント自己申告のトリガーパケットは新設しない。ホットパスは再利用スクラッチで定常ゼロアロケーションを維持する。
- **XR 側の fail-closed と秘密・状態境界（`s-1113`）**: XR からの 2 フェーズ Apply は Desktop と同じ `read_only` / `EDIT_SCENE` ゲート・hotswitch yield 中の多重発火抑止を通し、サムネイルアトラスはログアウト・接続切替・会員切替（`scope_epoch` 更新）時に GPU 側を即時ゼロクリアし、未承認外部 URL へ HTTP 送信しない。
- **計測と公開判断の分離（`s-1114`）**: [performance-measurement-plan.md](performance-measurement-plan.md) §2 の記録項目と [Protection_of_Minors_in_Calling_Services.md](../Protection_of_Minors_in_Calling_Services.md) §6.2 の遅延目標（mouth-to-ear p95 ≤ 200 ms、ローカル処理 ≤ 60 ms）に対する再現データを整備する。公開音声の §6.4 承認自体は別途判断する。
- **ライセンス・依存・分割**: 変更対象はすべて Tier ②（`MPL-2.0`）または計測スクリプト。新規外部クレート追加なし、`client/shared-sim` は `#![forbid(unsafe_code)]`・OS/時刻/描画非依存を維持し、各ファイルは 500 行以下を目安に責務分割する。

## 4. 参照

- [現行コード地図: client/shared-sim](../../0_doc/architecture/current/12_shared_sim.md) · [host-server](../../0_doc/architecture/current/11_host_server.md)
- [現行コード地図: client/app](../../0_doc/architecture/current/10_client_app.md)
- [現行コード地図: 音声・安全・モデレーションフロー](../../0_doc/architecture/current/flows/voice-safety.md)
- [パフォーマンス計測計画](performance-measurement-plan.md)
- [品質本線: Scene Store × Sim Arena](../scene_store_sim_arena.md)
- [信頼境界](../../0_doc/architecture/trust-boundary.md)
