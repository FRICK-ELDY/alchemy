# Alchemy 第2評価者 — 具体的な強み（2026-12-02）

## 採点基準

| 点数 | 基準 |
|:---:|:---|
| +1 | 正しく実装されている |
| +2 | 業界の一般的なベストプラクティスに沿う良い設計判断 |
| +3 | 同規模・同種プロジェクトの平均を明確に上回る |
| +4 | プロダクションレベルのゲームエンジン・OSSと比較しても遜色ない |
| +5 | このクラスの個人プロジェクトでは見ない卓越した実装 |

## 運営側コア

### auth-server — アイデンティティと revoke

- **認証ライフサイクルを狭い SSoT に閉じている** `+5`
  > User、Argon2、RS256/kid/JWKS、access revocation、refresh family、password reset/deactivate を auth に集約し、Room/CAS 権限を JWT へ混入させない。公開・認証・internal の HTTP 境界も分離されている。
  > 対象ファイル: `auth-server/lib/auth/accounts.ex`, `auth-server/lib/auth/token/keys.ex`, `auth-server/lib/auth_web/router.ex`

- **social revoke を mutation と同一 TX の durable outbox へ接続した** `+4`
  > 全 unfollow/unfriend は変更前の2hop影響 ownerを計算し、同一 transaction で outbox を作る。Dispatcher は claim lease・backoff・2xx 判定を持ち、world は rotate 成功後だけ event_id を記録する。通常 follower、friends_plus/followers_plus、world 一時失敗の前回穴を一つの配送契約で塞いだ。
  > 対象ファイル: `auth-server/lib/auth/social.ex:42-64,159-178,225-240`, `auth-server/lib/auth/world_notify/outbox.ex:44-177`, `auth-server/lib/auth/world_notify/dispatcher.ex:82-115`, `world-server/lib/world/rooms/room_key.ex:360-478`

### assets-server — CAS・VCS・流量

- **物理 CAS・Quota・読取権を別台帳に分離する** `+5`
  > CasObject は所有者を持たず、BlobRef が容量、BlobGrant/PlaceRead/RepoRead が読取権を担う。予約→TX外 CAS put→確定と orphan quarantine は並行同一 hash を破壊しない。
  > 対象ファイル: `assets-server/lib/assets/blobs.ex`, `assets-server/lib/assets/cas/`, `assets-server/lib/assets/quota/`

- **内容アドレス Spatial VCS の accept path が堅い** `+4`
  > 決定的 CBOR、Port verify、到達可能 graph、Grant/CAS の再検査、ref CAS、protected branch、Authorship/Release v2 を一つの境界へ集約する。
  > 対象ファイル: `assets-server/lib/assets/vcs/push.ex`, `assets-server/lib/assets/vcs/cert.ex`, `protocol/src/vcs_object.rs`

- **重い HTTP 入口を action 別 IP×sub と同時実行 gate で抑える** `+3`
  > blob PUT、negotiate、push、SpawnTicket を別 bucket にし、push は同一 sub 一本に限定する。2本目は body 読了前に 429 とし、別 sub を塞がない否定系もある。
  > 対象ファイル: `assets-server/lib/assets_web/plugs/rate_limit.ex:1-112`, `assets-server/lib/assets/vcs/push_gate.ex`, `assets-server/test/assets_web/plugs/rate_limit_test.exs:115-223`

### world-server — 門番

- **見る権利・計算ホスト・定義書込を分離した** `+5`
  > owner/eligible takeover、owner/editor canonical、active-host overlay、二段階 handover、lease CAS を別の権限として実装する。world は空間権威ではなく、永続定義と入室の門番に留まる。
  > 対象ファイル: `world-server/lib/world/rooms/lease.ex`, `world-server/lib/world/rooms/scene.ex`, `world-server/lib/world_web/controllers/room_controller.ex`

- **Room Token・HTTP PoP・鍵 epoch を多層化した** `+4`
  > `cnf.spk`、method/path/body/timestamp/nonce PoP、active-host ledger、Room AEAD current/prev epochを重ね、bearer盗難・replay・旧鍵を別層で閉じる。
  > 対象ファイル: `world-server/lib/world/http_pop.ex`, `world-server/lib/world/token.ex`, `world-server/lib/world/rooms/room_key.ex`

- **Scene CAS・budget・deny list を原子的に扱う** `+4`
  > canonical/overlay packed CAS、409時だけの SpawnTicket claim 解放、4096 entries/1MiB budget、canonical advance時のoverlay revision reset、deny+rotate一体 CASを持つ。
  > 対象ファイル: `world-server/lib/world/rooms/scene.ex:888-974`, `world-server/lib/world/rooms/room_key.ex:90-318`, `world-server/test/world_web/controllers/room_controller_test.exs:2783-3005`

## 共通契約・シミュレーション

### protocol

- **ワイヤ・暗号・世代・配送契約の SSoT** `+5`
  > PROTOCOL_PIN、Protobuf、f64描画境界、decode ceiling、AEAD AAD、session署名、generation/revision gate、tick decisionを独立 crate に集約する。
  > 対象ファイル: `protocol/proto/`, `protocol/src/lib.rs:83,818-820`, `protocol/src/wire_aead.rs`, `protocol/src/generation_gate.rs`

- **edit・sim_state・interest を固有コンテンツなしで拡張した** `+3`
  > EditProposal/Commit、planned handover、cell/lod key、SoftLease holder を下位層の汎用語彙として定義し、server=定義/client=実行を崩していない。
  > 対象ファイル: `protocol/proto/edit.proto`, `protocol/proto/render_frame.proto`, `protocol/src/edit_field.rs`

### client/shared-sim

- **Scene Store と Sim Arena を疎構造・密実行の別 SSoT にした** `+5`
  > Scene Store は SparseSet、property-level LWW、循環/時計drift拒否、Trash/RoomSnapshotを担当し、Sim Arenaは3面SoA、2-frame Carry-Over、dirty epochを担当する。ネットワーク・時計・wgpuを shared-sim へ持ち込まず、`#![forbid(unsafe_code)]` を維持する。
  > 対象ファイル: `client/shared-sim/src/scene_store/store.rs:1-218`, `client/shared-sim/src/sim_arena/arena.rs:1-249`, `client/shared-sim/src/lib.rs:1-78`

- **host façade から sparse state の第二コピーを除いた** `+4`
  > `LiveEditLedger` は検疫・tip・Save I/Oへ狭まり、親子・fields・entityの正は `SceneStore` に一本化された。SoftLease、Trash、op chain の境界も型で分離されている。
  > 対象ファイル: `client/host-server/src/live_edit.rs:1-47,93-129`

- **既定 Epoch の計算量と容量増加を限定した** `+4`
  > LBVH は `(morton, leaf_index)` で O(n) rebuildし、substep 0だけrebuild、残りはrefitする。既定 tick は全sheet `clone()`をやめ、`clone_columns_from`、scratch再利用、Arc recycleを使う。評価は計測対象Vecのgrowまでに限定され、全heap zero-allocationとは主張していない。
  > 対象ファイル: `client/shared-sim/src/spatial.rs:247-349`, `client/shared-sim/src/xpbd.rs:603-604`, `client/host-server/src/sim/epoch.rs:853-979`

### client/host-server

- **Untrusted input の多層 gate** `+5`
  > JWT/cnf、session signature、sequence、role capability、finite、Grab距離、rate、Leave/liveliness/TTLを物理適用前に検査する。
  > 対象ファイル: `client/host-server/src/session.rs`, `client/host-server/src/intent_rate.rs`, `client/host-server/src/finite.rs`

- **60Hz物理・配信・credential・handoverを別保証単位にした** `+4`
  > physics loop、dirty publish、credential worker、sim_state planned handoverを分け、cell keyframe回復とclient定期pruneを追加した。
  > 対象ファイル: `client/host-server/src/host_loop.rs`, `client/host-server/src/network_worker/publish/cell.rs:28,166-209,407-458`, `client/host-server/src/sim_state.rs`

## クライアント・転送

### client/app / HostSupervisor

- **受信 trust gate と GLB decode budget が描画前にある** `+5`
  > seal/attestation/signature/epoch/tick/finiteを検証し、GLB入力・展開・accessor・画像寸法を確保前後で制限する。
  > 対象ファイル: `client/trust/src/`, `client/app/src/asset_decode_budget.rs`, `client/app/src/mesh.rs`

- **Spatial Interest と回復を endpoint 側へ閉じた** `+4`
  > Moore per-key購読、near優先、enter snapshot、exit/定期prune、同tick merge、≤1Hz cell rosterにより、clientを中継化せず既定cell本線を収束させる。
  > 対象ファイル: `client/app/src/bus/frame.rs:426-591,1245-1487`, `client/host-server/src/network_worker/publish/cell.rs`

- **HostSupervisor の資格情報境界が明確** `+2`
  > access JWTはAUTH_PUSHし、refresh secretを子へ渡さない。remember-meはOS vault、host停止はlocalhost IPCとJob Object/PDEATHSIGに閉じる。
  > 対象ファイル: `client/app/src/host_supervisor.rs`, `client/app/src/refresh_vault.rs`

- **Dashを単一空間板・決定的view・多言語文字へ切り替えた** `+3`
  > `ui-core` はwall clock/RNG/I/Oを持たないview→Paint/Hit契約、`ui-text` はTier1 MSDFとframe-pin付きTier2 CJK atlas、Desktop/XRは同じ空間板とhit語彙を使う。旧CPU CanvasとのDual本線を撤回した判断も妥当である。
  > 対象ファイル: `client/ui-core/src/lib.rs:1-39`, `client/ui-core/src/builder.rs:40-138`, `client/ui-text/src/tier2.rs:1-159`, `client/app/src/spatial_lens/`

### relay-server / relay-agent / edge

- **短命 mTLS・role ACL・Room AEAD を分離した** `+4`
  > CSR-only証明書、forced CN、Allocation JWT、default-deny非対称ACLを分け、zenohdへJWT解釈を持ち込まない。Cloudflare Tunnel設定も公開HTTPと拠点IP秘匿の境界を維持する。
  > 対象ファイル: `relay-agent/src/lib.rs`, `relay-server/config.wan.json5:48-242`, `edge/cloudflared/`

## 横断評価層

### 品質・運用

- **テスト戦略が保証境界に追従する** `+5`
  > unit/否定系、cargo-fuzz、Compose/WAN E2Eを持つ。今回実行した client workspace 1,113件、protocol 125件、relay-agent 32件は全PASSした。
  > 対象ファイル: `.github/workflows/rust-ci.yml`, `.github/workflows/protocol-ci.yml`, `.github/workflows/host-fuzz-ci.yml`

- **CI・配布・マルチプラットフォーム gate がある** `+3`
  > cargo deny、unsafe crate-root、wasm ui-core/ui-text size budget、Android shared-sim check、Windows tester ZIP、Elixir strict compileを独立jobにする。
  > 対象ファイル: `.github/workflows/rust-ci.yml:90-224`, `.github/workflows/windows-release.yml`

- **評価駆動の改善を否定系と正本へ反映する** `+3`
  > 前回のrevoke、LBVH、Epoch clone、assets RL、kick deny、cell回復、overlay、CI volumeを小sliceで実装し、保証/非保証を明文化した。
  > 対象ファイル: `.workspace/roadmap/slices/x00d7-social-revoke-complete.md` 〜 `.workspace/roadmap/slices/x010c-dash-sim-network-split.md`

- **readiness・loopback metrics・失敗分類が境界ごとにある** `+3`
  > public livenessと依存readiness、loopback限定metrics、storage 503、conflict 409、rate/JWKS/tick durationを別信号にする。
  > 対象ファイル: `world-server/lib/world/ready.ex`, `assets-server/lib/assets/ready.ex`, `client/host-server/src/metrics.rs`

**強み合計: +96**
