# Alchemy 第2評価者 — 提案（2026-12-02）

## 採点基準

| 点数 | 基準 |
|:---:|:---|
| 0 | 現時点では存在しないが、実装すればプロジェクトの価値を高める提案 |

## 運営側コア

### world-server

- **kick と active-host revoke を単一 CAS にする** `0`
  > kick対象がactive hostなら、deny+epoch rotateと同時にhost lease/claimを解除し、overlayをsession終了規則でclearする。既発行host-token操作にもdeny再確認を入れ、ownerが直ちにtakeover可能な否定系を固定する。
  > 対象ファイル: `world-server/lib/world/rooms/room_key.ex`, `world-server/lib/world/rooms/lease.ex`

- **Verifier を「波及操作検証」へ改名・再定義する** `0`
  > Spot-Check façadeを削除するか、Save/RoomSnapshot/所有権付与のschema・finite・seal・op-chain検証Behaviourへ置き換える。ライブ計算の正当性は保証しないとoverview/trust-boundaryへ明記し、Proprietary統計をOSSへ混入させない。
  > 対象ファイル: `world-server/lib/world/verifier/`, `.workspace/0_doc/architecture/overview.md`, `.workspace/0_doc/architecture/trust-boundary.md`

### assets-server

- **Origin Cert 鍵履歴と失効 envelope** `0`
  > v2の`kid`をhistorical public-key set、revocation、export APIへ結び、連合ノードがcurrent key注入なしでoffline verifyできるようにする。
  > 対象ファイル: `assets-server/lib/assets/vcs/cert.ex`

- **Spatial VCS clone/fetch と PR** `0`
  > 現行pushの決定的object/Grant/ref CASを再利用し、public/private RepoReadとshallow fetchを設計する。client `vcs-store` は薄いadapterに留める。
  > 対象ファイル: `assets-server/lib/assets/vcs/`, `client/vcs-store/`

## シミュレーション・配送

### client/host-server

- **despawn を preflight + compensate plan にする** `0`
  > Scene Store trash移動を副作用前に検証し、world overlay DELETE・physics tombstone・sparse移動を明示的planで実行する。途中失敗時は適用済み段階を逆順補償し、3面の一致をproperty testにする。
  > 対象ファイル: `client/host-server/src/live_edit.rs`, `client/host-server/src/host_loop.rs`

- **hot-path計測を全heapと本番metricsへ拡張する** `0`
  > 現行`EpochHotGrowCounter`の限定保証は維持しつつ、allocator計測で1k/4k entityのp50/p95/p99、allocation bytes、`publish_recycle_misses`を記録し、localhost metricsへ公開する。zero-allocation宣言はその結果に限定する。
  > 対象ファイル: `client/host-server/src/sim/epoch.rs`, `client/host-server/src/metrics.rs`

### protocol / relay

- **lod・edit runtime WAN E2E とproduction ACL同期** `0`
  > host lod put→guest受信、guest lod put→peer不達、guest EditProposal→host受信、guest EditCommit偽装→client discardを実行する。E2E ACLとproduction ACLは構造比較し、文字列タグだけでgreenにしない。
  > 対象ファイル: `client/trust/src/bin/trust-probe.rs`, `client/e2e-probe/src/main.rs`, `relay-server/config.wan*.json5`

- **AOI単位snapshotとbackpressure SLO** `0`
  > Interest enterごとのRoom全体snapshotをcell/lod queryableへ分割し、channel Full drop、resync回数、subscription churnを規模gateとして記録する。
  > 対象ファイル: `protocol/src/lib.rs`, `client/app/src/bus/frame.rs`, `client/host-server/src/network_worker/`

## クライアント・運用

### client/app

- **Dash coordinator の次段分割** `0`
  > `dash/mod.rs`をstate/chrome/home/tests、`network_worker/mod.rs`をsubscription/coordinator/metricsへ分け、公開re-exportを維持する。行数削減ではなく、lock・I/O・純関数の保証境界で切る。
  > 対象ファイル: `client/app/src/system_ui/dash/mod.rs`, `client/host-server/src/network_worker/mod.rs`

- **client自衛のmute/blockと非協力host Leave** `0`
  > Spot-Check断念後のB案を成立させるため、hostに依存しないLeave、ローカルmute/block、system UI非偽装を明示的な受入試験へする。
  > 対象ファイル: `client/app/src/system_ui/`, `client/app/src/surface/`

### 配布

- **署名付きWindows bundleとSBOM/provenance** `0`
  > tester ZIPへコード署名、SHA-256 manifest、SBOM、artifact attestationを付け、自動更新前に配布trust rootを固定する。
  > 対象ファイル: `.github/workflows/windows-release.yml`, `.scripts/pack-windows-zip.ps1`

- **長時間soakと統合SLO dashboard** `0`
  > 24時間のepoch rotation、handover、cell keyframe、outbox retry、host tick p99を同一dashboardで追い、短い単体テストでは見えないリークと収束遅延を検出する。
  > 対象ファイル: `client/host-server/src/metrics.rs`, `auth-server/lib/auth/world_notify/`, `world-server/lib/world/`
