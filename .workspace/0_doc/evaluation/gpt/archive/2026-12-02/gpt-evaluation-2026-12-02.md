# Alchemy 総合評価（第2評価者 GPT-5.6 Sol、2026-12-02）

## 評価条件

- 評価対象HEAD: `1e4937eb993ab0e87253530365dc23ef7466432c`
- 回帰起点: `57ca4523cc5107772c0629fa1e7449999ab07aa3`（2026-11-18）
- 変化量: 402 files、+51,110 / -10,119
- 対象: `auth-server`, `assets-server`, `world-server`, `protocol`, `client/host-server`, `client/shared-sim`, `client/app`, `launcher`, `relay-server`, `relay-agent`, `edge`, `shared/alchemy_*`
- 独立性: `evaluation/opus/`および2026-12-02当日まとめ文書は参照していない。過去の完了注記は仮説として、対象コード・テストを再読した。
- 境界: Proprietary quarantine/Spot-Checkヒューリスティック、将来目標、未実装機能そのものは減点していない。現行契約の実害と実装済み境界のみを採点した。

## 採点基準

| 点数 | 基準 |
|:---:|:---|
| +5 | 同クラスの個人OSSでは稀な卓越した実装 |
| +4 | プロダクション級OSSと比べても強い |
| +3 | 同種・同規模の平均を明確に上回る |
| +2 | 良い設計判断・一般的ベストプラクティス |
| +1 | 正しく実装されている |
| 0 | 将来提案、または未実装目標 |
| -1 | 局所的不足・検証穴 |
| -2 | 実害のある契約破れ・主要境界の不整合 |
| -3 | 複数系へ波及する重大な欠陥 |

## 総合スコア

| ブロック | 加点 | 減点 | 正味 |
|:---|---:|---:|---:|
| auth-server | +9 | 0 | +9 |
| assets-server | +12 | 0 | +12 |
| world-server | +13 | -4 | +9 |
| protocol / wire | +8 | -1 | +7 |
| client/shared-sim | +13 | 0 | +13 |
| client/host-server | +9 | -2 | +7 |
| client/app / launcher | +14 | -1 | +13 |
| relay-server / relay-agent / edge | +4 | 0 | +4 |
| 横断保証・CI | +14 | 0 | +14 |
| **合計** | **+96** | **-8** | **+88** |

> 正味スコアは **+88**。前回の「構想を実装へ落とす速度」は維持しつつ、今回はrevoke、LBVH、epoch buffer、cell recovery、HTTP流量制御、overlay revision、CI volumeをコードと否定系テストで閉じた。一方、kick後のactive-host権限残留とdespawnの複数面不整合は、現在の利用者へ実害が届くため強く減点した。

## ブロック別講評

### auth-server

- **認証SSoTとdurable social revoke** `+9`
  > RS256/kid/JWKS、refresh family、失効、social mutationと同一TXのoutbox、lease/backoff、world側idempotencyまでが一続きの契約になった。前回partialだったunfollow推移も通常・friends_plus・followers_plusを含めclosedと判定する。
  > 対象ファイル: `auth-server/lib/auth/accounts.ex`, `auth-server/lib/auth/social.ex`, `auth-server/lib/auth/world_notify/`

### assets-server

- **CAS/VCS/Quota境界とHTTP流量制御** `+12`
  > 物理object、容量、Grant、RepoReadを分離し、push accept pathは決定的objectとref CASを再検査する。HTTP入口はIP×sub bucketとpush concurrency gateを持ち、前回の無制限入口を解消した。
  > 対象ファイル: `assets-server/lib/assets/blobs.ex`, `assets-server/lib/assets/vcs/`, `assets-server/lib/assets_web/plugs/rate_limit.ex`

### world-server

- **epoch/deny/overlayの永続門番** `+13`
  > RoomKey CAS、token epoch、deny_subs、overlay_revision CAS、scene/save rate limitは、再起動・競合・stale writerの否定系を含む。
  > 対象ファイル: `world-server/lib/world/rooms/room_key.ex`, `world-server/lib/world/rooms/lease.ex`, `world-server/lib/world_web/controllers/room_controller.ex`

- **kick後もactive hostの既発行能力が残る** `-2`
  > denyとepoch rotateはguest join/publishを止めるが、active host claim/leaseとhost-token HTTP操作は解除されない。owner takeoverもlease存続中は妨げられる。
  > 対象ファイル: `world-server/lib/world/rooms/room_key.ex:278-318`, `world-server/lib/world/rooms/lease.ex:159-174,740-758`

- **Verifier契約が断念後の保証像と一致しない** `-2`
  > Spot-Check断念memoに対しoverviewと公開facadeはAuditEngine/spot_checkを残す。Noop注入点自体は不正ではないが、現在保証しないライブ正当性をarchitectureが期待させる。
  > 対象ファイル: `world-server/lib/world/verifier.ex`, `world-server/lib/world/verifier/audit_engine.ex`, `.workspace/0_doc/architecture/overview.md`

### protocol / wire

- **署名canonical bytesと用途別topic** `+8`
  > Intent/Frame/ManifestSeal/SpawnTicket、CBOR VCS object、cell/lod/edit/sim_stateのtopic grammarをRust正本に置き、host/client/relayで共有する。
  > 対象ファイル: `protocol/src/lib.rs`, `protocol/src/vcs_object.rs`, `protocol/tests/`

- **lod/editのruntime WAN E2Eが未固定** `-1`
  > ACL coverage scriptは文字列整合を検査するが、実際のhost/guest間配送・偽装拒否をprobeで観測していない。cell/sim_state/SpawnTicketは実行確認済みのため限定減点とする。
  > 対象ファイル: `.scripts/check-wan-acl-e2e-coverage.sh`, `client/trust/src/bin/trust-probe.rs`

### client/shared-sim

- **SoA・LBVH・rollback正本** `+13`
  > fixed-step、SoA sparse/dense、generation handle、snapshot/rollback、Morton radix+bottom-up BVHが同一simulation crateに集約された。LBVH buildは前回の範囲分割O(n²) scanを除去している。
  > 対象ファイル: `client/shared-sim/src/`, `client/shared-sim/benches/`

### client/host-server

- **権威hostとbounded epoch network worker** `+9`
  > hostが定義済みsimulationを実行し、bounded channel、recycle buffer、cell keyframe recovery、publisher epoch hot-grow計測を持つ。これは計測対象Vecのgrow保証であり、全heap zero-allocationとは評価していない。
  > 対象ファイル: `client/host-server/src/sim/epoch.rs`, `client/host-server/src/network_worker/`, `client/host-server/src/cell/`

- **despawn失敗でphysics/overlayとScene Storeが分岐する** `-2`
  > sparse despawn後のScene Store trash移動が失敗しても、復元・補償なしでphysics tombstoneとoverlay DELETEが進み得る。再起動後に永続sceneから復活する不一致を作る。
  > 対象ファイル: `client/host-server/src/live_edit.rs:34-46,678-711`, `client/host-server/src/host_loop.rs:1038-1081`

### client/app / launcher

- **描画境界・Dash・feel_edit・配布導線** `+14`
  > RenderFrame SoA、system UIとcontent surfaceの分離、readonly social、host/join動線、bounded bus、feel_editのundo/redoとblob参照、launcher更新境界が実装されている。
  > 対象ファイル: `client/app/src/render/`, `client/app/src/system_ui/`, `client/app/src/feel_edit/`, `launcher/`

- **coordinatorの責務密度がなお高い** `-1`
  > 分割は進んだが、`dash/mod.rs`約3006行、`sim/mod.rs`約2413行、`network_worker/mod.rs`約1752行に状態遷移・I/O・表示調停が残る。局所変更のレビュー保証が弱い。
  > 対象ファイル: `client/app/src/system_ui/dash/mod.rs`, `client/host-server/src/sim/mod.rs`, `client/host-server/src/network_worker/mod.rs`

### relay-server / relay-agent / edge

- **Zenohをtransport/ACL境界に限定** `+4`
  > relayはtopic ACLとlivenessを担い、simulationやcontent固有知識を持たない。agentも設定・process supervisionへ閉じている。
  > 対象ファイル: `relay-server/`, `relay-agent/`, `edge/`

### 横断保証・CI

- **trust-boundary・ライセンス・volume gate** `+14`
  > Apache/MPL/BSL/Proprietary境界、wire/host/clientの保証表、production compose volume、WAN ACL、Rust workspace testsがCIへ接続されている。
  > 対象ファイル: `.workspace/0_doc/architecture/trust-boundary.md`, `.github/workflows/`, `.scripts/ci.sh`

## 前回弱点の回帰判定

| # | 項目 | 前回 | 今回 | 根拠 |
|---:|:---|:---:|:---:|:---|
| 1 | social revoke（unfollow・推移・outbox） | open/partial | **closed** | mutation同一TX outbox、2hop影響owner、retry/idempotencyを確認 |
| 2 | kick denied_subs | open | **closed** | deny+epoch rotateと否定系を確認。active-host残留は別の新規弱点 |
| 3 | LBVH O(n²) | open | **closed** | radix後のbottom-up range構築へ置換 |
| 4 | assets HTTP RL | open | **closed** | IP×sub/action bucketとpush gateを確認 |
| 5 | Epoch clone | open | **closed** | recycle bufferとhot-grow counterを確認。全heap保証には拡張しない |
| 6 | cell回復 | open | **closed** | gap検知、keyframe要求、full再構築を確認 |
| 7 | 新ワイヤE2E | open | **partial** | cell/sim_state/SpawnTicketはruntime、lod/editは文字列突合のみ |
| 8 | scene/save RL | open | **closed** | action別rate limitとテストを確認 |
| 9 | overlay revision | open | **closed** | expected revision CASとstale rejectを確認 |
| 10 | CI volume | open | **closed** | production composeの永続volume gateを確認 |
| 11 | dash/sim/network分割 | open | **partial** | module抽出済みだが主要coordinatorが巨大 |
| 12 | 古いsmoke経路 | open | **closed** |現行起動・probeへ更新済み |
| 13 | trust-boundary欠行 | open | **closed** | host/client/wire/Proprietary保証境界を文書化 |

> 回帰サマリ: **closed 11 / partial 2 / open 0 / superseded 0**。closedは前回注記ではなく、今回の対象コード・テストを再読した判定である。

## 実行確認・CI

| 対象 | 結果 | 件数・制約 |
|:---|:---:|:---|
| `client cargo test --workspace` | PASS | 1,113 passed / 0 failed / 2 ignored |
| `protocol cargo test` | PASS | 125 passed |
| `relay-agent cargo test` | PASS | 32 passed |
| auth/world/assets Docker build | PASS | 3サービスともElixir app compileまで確認 |
| auth-server quality+test | PASS | format / warnings-as-errors / Credo、143 tests / 0 failures |
| world-server quality+test | PASS | format / warnings-as-errors / Credo、250 tests / 0 failures |
| assets-server quality+test | PASS | format / warnings-as-errors / Credo、249 tests / 0 failures |
| shared Elixir packages | 未実行 | 上記bash環境制約。静的読解と呼出元テストで評価 |

> Rust主要経路は合計1,270件、Elixir 3サービスは合計642件が成功した。Rust ignored 2件はfailedに数えていない。Windowsに`/bin/bash`がないため`.scripts/ci.sh`自体ではなく、Docker内で同等のformat / strict compile / Credo / testを実行した。authの初回並列再構築はexit 137、worldの初回はstale test dependencyで失敗したが、依存をclean/compileして単独再実行し成功した。shared単体は未確認範囲として残す。

## トップ弱点

1. **kick後もactive hostが既発行tokenで操作・lease更新可能** `-2`
2. **Spot-Check断念後もarchitecture/Verifier APIが旧期待を残す** `-2`
3. **despawn sparse反映失敗時にphysics/overlayとScene Storeが分岐** `-2`
4. **lod/editのruntime WAN E2E不足** `-1`
5. **dash/sim/network coordinatorの残存肥大** `-1`

## OSS・商用プラットフォームとの比較

| 比較対象 | Alchemyが強い点 | まだ届かない点 |
|:---|:---|:---|
| Bevy / Godot | server-defined execution、署名wire、Room epochまで統合 | editor成熟度、asset import、platform breadth、長期性能実績 |
| Resonite / VRChat | Spatial VCS、content-addressed scene、OSS trust-boundary | creator UX、social規模、moderation運用、配布基盤 |
| Zenoh | topic grammarとRoom ACLを上位契約として厳密化 | transport自体の成熟度・interop・観測運用はZenoh依存 |
| Phoenix / Ash | revoke/outbox/leaseをdomain contractへ接続 | production SLO、multi-region障害実績、運用自動化 |

> 個別サブシステムの成熟度をBevy/Godot全体と同一視はできない。一方、認証・CAS・署名wire・権威hostを一つの検証可能なOSS境界へ統合した点は、同規模個人プロジェクトを明確に上回る。+88は機能数ではなく、今回直接検証できた保証へ限定した評価である。

## 結論

Alchemyは、旧Elixir権威実行を捨てたRust host-server正本、SoA simulation、署名wire、永続Room門番、Spatial VCSを実装として接続した。前回P1の大半をclosedへ移した改善幅は大きい。次の優先順位は機能追加ではなく、(1) kickとactive host revokeの原子化、(2) despawnの複数面transaction、(3) Verifier保証の再定義、(4) lod/edit runtime E2Eである。

詳細:
- `.workspace/0_doc/evaluation/gpt/gpt-specific-strengths-2026-12-02.md`
- `.workspace/0_doc/evaluation/gpt/gpt-specific-weaknesses-2026-12-02.md`
- `.workspace/0_doc/evaluation/gpt/gpt-specific-proposals-2026-12-02.md`
