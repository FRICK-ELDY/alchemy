# Alchemy 第2評価者 — 具体的な弱み（2026-12-02）

## 採点基準

| 点数 | 基準 |
|:---:|:---|
| -1 | 改善余地あり。動作はするが設計・品質上の軽微な問題 |
| -2 | 重要な機能・設計の欠如。放置すると将来の拡張を阻害する |
| -3 | 設計上の明確な欠陥。バグ・クラッシュ・性能劣化を引き起こしうる |
| -4 | プロジェクトの価値命題を損なう重大な欠如 |
| -5 | プロジェクトの根幹を揺るがす致命的欠陥 |

## 運営側コア

### world-server — kick と host lease

- **kick 後も既発行 host Token で active host が HTTP 操作と lease 更新を継続できる** `-2`
  > `kick_sub/3` の単一 CAS は `denied_subs`・Room key・handover candidate だけを更新し、`active_host_sub` / `host_lease_expires_at` は解除しない。Token 新規発行・takeover・handover accept は deny を見るが、host-token 操作は `renew_host_lease` → `ensure_active_host` で進み、`cas_renew_active_host/2` に deny 条件がない。このため owner が悪意ある委譲 host を kick しても、既発行 Room Token の期限までは overlay/attestation/seal 等を継続し、lease も延長できる。改善方針は kick CAS で対象が active host なら dormant 化・lease/claim clear・overlay clear を同時に行い、host-token 門番でも deny を再確認すること。
  > 対象ファイル: `world-server/lib/world/rooms/room_key.ex:278-318`, `world-server/lib/world/rooms/lease.ex:159-174,740-758`, `world-server/lib/world_web/controllers/room_controller.ex:612-838`

### world-server / architecture — Verifier 方針

- **Spot-Check 断念後も正本 architecture と公開 Behaviour が旧保証を示す** `-2`
  > 2026-12-02 の設計判断は「host の計算正当性を world から保証しない」だが、`overview.md` は依然として verifier が RenderFrame を抜き打ち監査し Token を剥奪すると描き、`AuditEngine` も「ledger / liveliness / failover orchestration callers」を保証文に残す。実コードの façade は caller 未配線と明記しており、設計正本・公開注入面・採用方針が三者不一致である。誤ったセキュリティ期待を生むため、B案の「ライブは host 信頼、波及は world 検証、client 自衛」へ正本と型名を更新すべきである。
  > 対象ファイル: `.workspace/roadmap/memo/host-verifier-abandon-redesign.md:10-27,50-64`, `.workspace/0_doc/architecture/overview.md:117,201,256`, `world-server/lib/world/verifier.ex:1-17`, `world-server/lib/world/verifier/audit_engine.ex:1-27`

## 共通契約・シミュレーション

### client/host-server — Scene Store 整合性

- **despawn の sparse 反映失敗時に物理・overlay と Scene Store が分岐する** `-2`
  > HostLoop は physics / overlay DELETE 後に `note_live_despawn` を呼ぶ。trash 移動が失敗すると tip を Reject するだけで、既に適用した scene/physics 行を戻さない。コード自身も「sparse may stay live」と非保証化しており、セッション構造 SSoT と実行面の不一致が operator retry / Leave まで残りうる。改善方針は sparse の preflight を副作用前に置くか、失敗時に overlay・physics を補償して元状態へ戻す transaction plan を作ること。
  > 対象ファイル: `client/host-server/src/live_edit.rs:34-46,678-711`, `client/host-server/src/host_loop.rs:1038-1081`

### protocol / WAN E2E

- **新ワイヤ E2E は cell・sim_state までで、lod・edit は実配送を検査しない** `-1`
  > cell は guest put 非配送、sim_state は guest subscribe 非配送、SpawnTicket は二重 claim を実行確認する。一方 `check-wan-acl-e2e-coverage.sh` の lod/edit は ACL 文字列の存在確認だけで、probe 側に `frame_lod_key` / `edit_key` の runtime assertion がない。production `config.wan.json5` との drift も非保証であり、前回の「cell/lod/edit/sim_state」弱点は partial である。
  > 対象ファイル: `.scripts/check-wan-acl-e2e-coverage.sh:1-53`, `client/trust/src/bin/trust-probe.rs:833-1028`, `client/e2e-probe/src/main.rs`, `relay-server/config.wan.e2e.json5`

## 変更容易性

### client/app / host-server — 分割残件

- **抽出後も主要 coordinator が 1,700〜3,000 行に残る** `-1`
  > x010c でタブ・sim backend・publish family は分離されたが、`dash/mod.rs` は約3,006行、`sim/mod.rs` は約2,413行、`network_worker/mod.rs` は約1,752行である。特に DashState/chrome/Home/tests と network orchestration が同じ保証単位に残り、変更影響範囲はまだ広い。挙動上の障害ではないため -1 とする。
  > 対象ファイル: `client/app/src/system_ui/dash/mod.rs`, `client/host-server/src/sim/mod.rs`, `client/host-server/src/network_worker/mod.rs`

**弱み合計: -8**
