# Alchemy — プラス点詳細（第1評価者 Claude Opus 5.5 / 2026-12-02）

> 評価対象コミット: `1e4937e`（main）。前回（自系統）`57ca452` から 206 コミット。
> 前回からの継続項目は「継続」として当日コードで存在を確認したうえで点を据え置き、同じ根拠での再加点はしない。今回新たに確認した設計は「新規」、前回の弱点を閉じたことで評価が上がったものは「格上げ」と付記する。前回の減点を塞いだだけの修正（例: `scene/save` の RL 追加）は加点しない。
> 第2評価者（`gpt/`）の文書と当日まとめは参照していない。

## 採点基準

| 点数 | 基準 |
|:---:|:---|
| +1 | 正しく実装されている。問題はないが特筆するほどではない |
| +2 | 業界の一般的なベストプラクティスに沿った、良い設計判断 |
| +3 | 同規模・同種プロジェクトの平均を明確に上回る実装 |
| +4 | プロダクションレベルのゲームエンジン・OSSと比較しても遜色ない実装 |
| +5 | このクラスの個人プロジェクトでは見たことがないレベルの卓越した実装 |

| ブロック | 観点 | 小計 | 前回 |
|:---|:---|---:|---:|
| 運営側コア | auth-server | +29 | +27 |
| 運営側コア | assets-server | +43 | +41 |
| 運営側コア | world-server | +74 | +70 |
| 共通契約 | protocol/ | +49 | +48 |
| 共通契約 | client/shared-sim | +21 | +11 |
| ホスト端末 | client/host-server | +65 | +60 |
| ホスト端末 | client/app（HostSupervisor 含む） | +74 | +67 |
| ホスト端末 | launcher/ | 対象外（退役） | 対象外 |
| 転送・エッジ | relay-server / edge / relay-agent | +26 | +26 |
| 横断 | テスト戦略 | +37 | +34 |
| 横断 | 可観測性 | +11 | +10 |
| 横断 | エラーハンドリング | +9 | +9 |
| 横断 | 変更容易性・保守性 | +14 | +14 |
| 横断 | 開発者体験（DX） | +10 | +10 |
| 横断 | セキュリティ・配布可能性 | +18 | +18 |
| 横断 | プロジェクト全体設計 | +24 | +22 |
| | **合計** | **+504** | **+467** |

---

## 技術評価層 — 運営側コア

### auth-server（アイデンティティ SSoT）

- **Refresh Token のファミリー回転・再利用検知・行ロック付き回転、RS256 + `kid` + 検証鍵ローテ（継続）** `+8`
  > 前回どおり（+4 / +4）。当日 auth 143 tests で回帰なし。
  > 対象ファイル: `auth-server/lib/auth/`

- **多軸 rate limit・列挙 / タイミング対策・失敗分類ログ・S2S 内部トークンの prod fail-closed・パイプライン分離・loopback metrics・Follow / Friendship の DB 制約・`/ready` 分離（継続）** `+18`
  > 前回の +6 / +4 / +5 / +2 / +1 を据え置き。#319（空・空白のみ identifier のログインを 401 に）は既存方針の範囲の修正なので加点しない。
  > 対象ファイル: `auth-server/lib/auth_web/`, `auth-server/lib/auth/social.ex`

- **関係解除の通知を「同一 TX の durable outbox → `FOR UPDATE SKIP LOCKED` の claim → 指数バックオフ再送 → world の `event_id` 冪等消費」にした（格上げ・x00d7）** `+2`
  > 前回の「fire-and-forget の S2S フック」（+1）を置き換える。`unfollow` / `unfriend` はグラフ変更と `Outbox.insert!` を同じ `Repo.transaction` で行い（`social.ex` L50-66, L166-178）、コミット後に Dispatcher を起こす。`claim_due/1` は行ロック付き SELECT → `attempts` 加算 + 30 秒のリースを 1 TX で行い（`outbox.ex` L86-124）、並行 drain の二重 claim とクラッシュ時の取りこぼしを両方防ぐ。配送済み行は 7 日で purge し、監査ログと混同しない（L154-167）。world 側は「回転に全部成功してから `event_id` を記録」（`relation_events.ex` L5、`room_key.ex` L405-420）なので、途中失敗は auth の再送でやり直される。Transactional Outbox パターンを教科書どおりに置いた。Dispatcher のタイマー増殖バグは weaknesses で別に -2 とした。
  > 対象ファイル: `auth-server/lib/auth/social.ex`, `auth-server/lib/auth/world_notify/outbox.ex`, `auth-server/lib/auth/world_notify.ex`

- **影響を受ける Room owner を、グラフ変更の**前**に 2 hop の安全側上界で計算する（新規・x00d7）** `+1`
  > `affected_owner_subs/2`（`social.ex` L227-241）は `a`・`b`・双方の friends・双方の followees を、mutate 前に列挙する。friends_plus（共通フレンド経由）・followers_plus（followee の followee 経由）の視聴資格が変わりうる owner はこの集合に必ず含まれ、前回指摘した「第三者 owner の部屋の鍵が回らない」が閉じる。過剰回転は許容と明記しており、安全側に倒す判断も正しい。
  > 対象ファイル: `auth-server/lib/auth/social.ex`（L227-284）

### assets-server（CAS・Quota・門番）

- **CAS からの access 剥離と GET の Grant / PlaceRead 門番、reaper / orphan GC、Quota 予約 → CAS put → 確定、検疫 Behaviour、BLAKE3 Port プール、メタ / バイナリ分離と s3 302、Drive の Grant 要求、Origin Cert v2、`nosniff`、生 body 受信、Spatial VCS push、SpawnTicket 発行（継続）** `+41`
  > 前回の 12 項目（+7 / +3 / +5 / +2 / +4 / +6 / +1 / +3 / +2 / +3 / +4 / +1）を据え置き。当日 assets 249 tests が CI 初回から通過。ライセンス境界（pgvector 等を OSS に置かない）も維持。
  > 対象ファイル: `assets-server/lib/assets/`, `assets-server/lib/assets_web/`

- **重い書き込み経路だけに IP × `sub` の二軸 rate limit を掛け、VCS push は body を読む前に「1 ユーザー同時 1 本」をプロセス監視付きで確保する（新規・x00d9）** `+2`
  > path 依存の `shared/alchemy_rate_limit`（`mix.exs` L39）を使い、`:user_auth` の後段にだけ `:rate_limited` パイプラインを挟む（`router.ex` L8-35）。対象は blob put・inventory put・negotiate・push・spawn_tickets で、閾値はすべて env で上書きできる（`config/runtime.exs` L193-255）。`PushGate` は `Process.monitor` で保持者の死亡時に自動解放し（`push_gate.ex` L42-77）、busy のときは**リクエスト body を読まずに** `connection: close` 付き 429 を返す（`vcs_controller.ex` L51-88）。12 MiB の body を読んでから断る、という典型的な失敗を避けている。
  > 対象ファイル: `assets-server/lib/assets_web/plugs/rate_limit.ex`, `assets-server/lib/assets/vcs/push_gate.ex`, `assets-server/lib/assets_web/controllers/vcs_controller.ex`

### world-server（案内所・門番・監査）

- **ManifestSeal・短命 mTLS・PlaceRead `exp`・HostAttestation / Seal の typ・aud 分離・host HTTP の Ed25519 PoP・Room 鍵 epoch・canonical revision CAS・jti 軸 RL・永続 owner と計算 host の分離・Room 上限 TX・catalog の秘密非返却・seal Port プール・CSPRNG 鍵・二軸 RL・`cnf.spk`・Ash + SQLite と 503 分離・Verifier 注入点・`wire_cap` 分離（継続）** `+51`
  > 前回の継続 18 項目（+4 / +3 / +3 / +3 / +4 / +4 / +2 / +2 / +3 / +1 / +2 / +2 / +2 / +2 / +2 / +8 / +2 / +3）を据え置き。当日 world 250 tests が通過。Verifier の注入点は当日メモで「Spot-Check 断念」と方針が変わったが、コード上は Noop 既定の注入点のまま正しく動いているので点は据え置く。
  > 対象ファイル: `world-server/lib/world/`, `world-server/lib/world_web/`

- **HostDelegation（canonical は owner ∪ editor・takeover host は overlay だけ・takeover は owner ∪ eligible）、handover の二段階 CAS、SceneBudget、PoP nonce、owner の鍵ローテと関係解除ローテ、SpawnTicket の 1 回消費、catalog RL と epoch API、`Rooms` ファサード + `FallbackController`、overlay → canonical Save（継続）** `+19`
  > 前回の新規 10 項目（+4 / +2 / +2 / +1 / +2 / +3 / +1 / +2 / +1、Save +1）を据え置き。
  > 対象ファイル: `world-server/lib/world/rooms/`, `world-server/lib/world/spawn_ticket.ex`

- **kick を「拒否リストへの追加 + 鍵ローテ」の 1 回の epoch CAS にし、Token 発行・takeover・handover accept / nominate の 4 箇所で拒否する（新規・x0105）** `+2`
  > `kick_sub/3` は owner のみ・既に拒否済みなら再ローテしない冪等・一致する `handover_candidate` をクリア（`room_key.ex` L77-115）。`denied?/2` は owner を決して拒否しない（L68-74）。`PUT …/denied` の絶対置換は「追加があれば同 CAS で回転、縮小だけなら epoch-CAS で列だけ更新」と、並行 kick との競合を CAS で正しく扱う（L126-212）。Token 発行（`room_controller.ex` L277, L515-517）・takeover（`lease.ex` L392-400）・accept（L306-323）・nominate（L271-277）が同じ述語を使う。RL も visibility バケットに入れた（`rate_limit.ex` L109-114）。VRChat のインスタンス ban、Matrix の ban + MLS Remove に相当する効果が、HTTP 1 本・CAS 1 回で成立した。active host の lease が残る件は weaknesses で -1。
  > 対象ファイル: `world-server/lib/world/rooms/room_key.ex`, `world-server/lib/world/rooms/lease.ex`, `world-server/lib/world_web/controllers/room_controller.ex`

- **relation_changed を `event_id` で冪等に消費し、記録は「全 Room の回転に成功した後」だけにする（新規・x00d7）** `+1`
  > `RelationEvents.applied?/1` で既処理なら即 200、未処理なら回転 → 成功時のみ `record/1`（`room_key.ex` L397-420、`relation_events.ex` L5-45）。部分失敗は記録せずに auth の再送へ委ね、「過剰回転は可・取りこぼしは不可」の非対称を正しく選んでいる（L468 のコメント）。内部トークンは長さ一致後に `Plug.Crypto.secure_compare`（`plugs/internal_token.ex` L34-49）。
  > 対象ファイル: `world-server/lib/world/relation_events.ex`, `world-server/lib/world/rooms/room_key.ex`

- **canonical を進める CAS で overlay revision を 0 に戻し、packed revision の単調性を保ったまま時限式の上限を外した（新規・x0109）** `+1`
  > `canonical × 1_000_000 + overlay`（`internal.ex` L11）のうち、save / scene CAS は overlay を `empty_overlay()`（rev 0）に置き換える（`scene.ex` L8-9, L336, L890, L946-950）。canonical が +1 されるので packed 値は単調のまま。takeover / dormant の overlay クリアは従来どおり +1 で、上限超過は `overlay_clear_headroom_sql/0` で fail-closed（`internal.ex` L45-59）。GenRev を巻き戻さない原則と、長寿命の部屋が詰まない運用性を両立した。
  > 対象ファイル: `world-server/lib/world/rooms/scene.ex`, `world-server/lib/world/rooms/internal.ex`

---

## 技術評価層 — 共通契約層

### protocol/（ワイヤ契約 SSoT）

- **Room 鍵 AEAD v2・制御面署名の canonical bytes・HTTP PoP lockstep・decode 上限 / 単調ゲート / チャネル責務 / 配送クラス・Port framing と `PROTOCOL_PIN` 運用・USER_ROOT 帯・`validate_room_id` 共有ベクタ・VCS object の決定的 CBOR・Spatial Interest キー体系・`sim_state` / `edit` proto・新ワイヤの decode 上限（継続）** `+48`
  > 前回の 11 項目（+5 / +2 / +2 / +15 / +12 / +2 / +2 / +3 / +2 / +2 / +1）を据え置き。当日 protocol 125 tests 通過。
  > 対象ファイル: `protocol/src/`, `protocol/proto/`

- **Inspector の POS スクラブを加算的な `EditSetField.field_id`（f64 LE・非有限値は decode で拒否）にし、SoftLease は reject コードと `lease_holder_actor_id` を pin 更新つきで足した（新規・x00f2 / x00f3）** `+1`
  > `decode_f64` は 8 バイト厳密・`is_finite` のみ受理（`edit_field.rs` L48-52）。未知 field_id は `OP_UNSUPPORTED` に落ちるので pin を上げずに済む範囲と、`EditCommit` にフィールドを足して pin を `0.25.0-x00f3` に上げる範囲（`lib.rs` L78-83）を区別している。f64 を描画境界の空間量とする方針とも一致。
  > 対象ファイル: `protocol/src/edit_field.rs`, `protocol/src/lib.rs`, `protocol/proto/edit.proto`

### client/shared-sim

- **SoA `EpochSheet` と Flat LBVH、`FrameBridge` / `EpochSnapshotPair`、MVCC page と確保上限テスト、安全 SIMD のビット一致、dirty delta コーデック共有、不等式接触（継続）** `+11`
  > 前回の 6 項目（+3 / +1 / +3 / +1 / +2 / +1）を据え置き。MVCC（`sim_pages/`）は凍結扱いだが、テストとともに残っている。
  > 対象ファイル: `client/shared-sim/src/`

- **LBVH を `(morton, leaf_index)` の添字引きで O(n) 構築にし、サブステップ 2 回目以降は「全葉を検証してから書く」fail-closed の refit にした（新規・x00d8）** `+2`
  > `rebuild_from_sheet` は葉 AABB を `scratch_leaf_aabbs[leaf_index]` で引き（`spatial.rs` L245-306）、radix sort も常駐スクラッチを再利用する（L126-176, L272-279）。`refit_from_sheet` は葉数・各葉の readiness をすべて確かめてから AABB を書き、不一致なら**木を一切変えずに** `false` を返して呼び出し側に再構築させる（L343-420）。「親は子より後ろに積む」構築時の不変条件を `debug_assert` で固定し、昇順 1 パスの refit を正当化している。前回 -2 の O(n²) を、単なる修正ではなく parry 系の rebuild / refit 分離の形で閉じた。
  > 対象ファイル: `client/shared-sim/src/spatial.rs`, `client/shared-sim/src/xpbd.rs`

- **既定の EpochXpbd 経路を `clone_columns_from`（容量再利用）+ Arc recycle にし、列ごとの grow を数える `EpochHotGrowCounter` で「暖機後 0 回 / tick」をテスト固定した（新規・x0106）** `+1`
  > `tick_start_scratch`・publish 用 2 面・`commit_prev_from_curr` のいずれも `clone()` ではなく容量を再利用する列コピー（`sim/epoch.rs` L856-861, L950-968、`xpbd.rs` L76-85、`tape.rs` L371-390）。`epoch_step_dt_hot_grow_bounded_after_warmup`（`sim/mod.rs` L529-544）が host の `step_dt` 全体で 0 grow を確かめる。証明した経路と走る経路が別、という前回の構図が解消した。計測対象が自前カウンタで GlobalAlloc ではない点、LBVH 構築バッファは数えない点は非保証に明記（`spatial.rs` L11-13）。
  > 対象ファイル: `client/host-server/src/sim/epoch.rs`, `client/shared-sim/src/tape.rs`, `client/shared-sim/src/xpbd.rs`

- **Scene Store を Host-Sequenced の apply エンジンとして実装: Property 単位 LWW・Kleppmann 型の循環 MoveNode 拒否・未来時計の LWW 乗っ取り拒否・祖先探索の深さ上限（新規・x00dd〜x00e3）** `+3`
  > `ApplyOutcome` は Applied / AppliedAsReparent / RejectedCycle / RejectedStale / RejectedClockDrift / RejectedMissing / RejectedInvalidId / RejectedDepthExceeded を区別し、Reject は store を変えない（`scene_store/store.rs` 冒頭〜L45）。`MAX_PARENT_HOPS = 256` で壊れた親鎖でも無限ループしない（L12-17）。`lamport > max + MAX_LAMPORT_DRIFT` の拒否は、悪意ある参加者が巨大な Lamport 時刻で全プロパティを奪う攻撃を塞ぐ。論理削除は TRASH への MoveNode + 件数 / TTL の GC（`trash.rs` L4-17）。Kleppmann の「Move 操作付き木 CRDT」の要点（循環拒否）を、host が直列化する前提に合わせて小さく実装しており、Resonite の Slot ツリーより一段厳密。
  > 対象ファイル: `client/shared-sim/src/scene_store/`

- **Sim Arena を「Prev / Published / Work の 3 面 SoA + 2 フレーム dirty Carry-Over（dirty 行だけ写す）+ SimPatch Drain」にし、TELEPORT の寿命を Published 1 epoch に限定した（新規・x00da〜x00dc / x00eb）** `+2`
  > 全列長の一致を private 列 + `resize` で保証（`sim_arena/arena.rs` L17-45）。Carry-Over は `prev_dirty ∪ prev2_dirty` の行だけ pos / rot / state を写し、全面コピーしない。`rotate_faces` で Published を離れる面の TELEPORT を落とすので、3 面目に snap が残り続ける事故を構造的に防ぐ（`sim_arena/mod.rs` 冒頭）。Ring3 読み手は Work に触れない、という読み書きの境界も明示。まだ正本になっていない点は weaknesses（保守性 -1）で扱った。
  > 対象ファイル: `client/shared-sim/src/sim_arena/`

- **op_chain の digest を独自ドメイン分離（`alchemy.op_chain.v1\0`）した BLAKE3 で定義し、SetField の楽観ロック用ハッシュと意味を分けた（新規・x00e5）** `+1`
  > `OP_CHAIN_DOMAIN` を前置した正規バイト列（`op_chain.rs` L1-45）。「同じ blake3 だが SetField の lock-hash 形式変更を op_chain のスキーマ変更と見なさない」と所有権を書き分けている。当日メモで役割を「永続化整合 + 通報時の証拠チェーン」へ変える予定だが、その用途にもそのまま使える。
  > 対象ファイル: `client/shared-sim/src/scene_store/op_chain.rs`

- **AvatarRig の揺れもの XPBD を Slot 管理外のバッファに分け、剛体ソルバの境界を Noop + `COMP_RIGID_BODY` の注入点に留めた（新規・x00e8 / x00e9）** `+1`
  > 揺れもの（二次動作）を空間状態の SSoT に混ぜず、アバター側の局所バッファで回す線引きは VRChat PhysBones / Resonite DynamicBone と同じ判断。
  > 対象ファイル: `client/shared-sim/src/avatar_rig/`

---

## 技術評価層 — ホストユーザー端末

### client/host-server（Untrusted 計算ホスト）

- **credential worker、network worker 分離、bind 照合と Intent セッション表と Presence 三重解放、`session_pub` キーの RL、`room_token/` 分割と PoP、inventory worker、JWKS SWR / move クランプ / 60/30Hz 分離 / 入力ゲート順 / Token 厳格検証 / poison 致命扱い、`HostLoop::tick`、`PoseScratchPool`、Room AEAD の epoch 単調採用、world 定義 scene からの XPBD 構築、AUTH_PUSH の ParentBroker 限定、決定的 edit レーン、30Hz dirty delta、`sim_state` 土台、Spatial Interest host 側、未知 sim backend の起動拒否（継続）** `+60`
  > 前回の 17 項目を据え置き。当日 host-server 295 tests（lib 99 + bin 196）が通過。
  > 対象ファイル: `client/host-server/src/`

- **live edit を SceneStore の薄いファサードにし、host 側に第 2 のコピーを持たず、構造編集は SoftLease → sparse 適用 → FrameBridge barrier → tip、失敗は LIFO ロールバックで tip を巻き戻さない（新規・x00e0〜x00e5）** `+2`
  > 契約がモジュール冒頭に箇条書きで固定されている（`live_edit.rs` L1-46）。SoftLease は「`allows` は TTL を延長せず判定だけ、`try_acquire` は sparse 成功後だけ」と、失敗した試行がロックを奪わない順序になっている。barrier 失敗でも SoftLease を保持し、同じ actor の再試行中に他者が割り込めない。despawn 失敗時のずれは weaknesses で -1。
  > 対象ファイル: `client/host-server/src/live_edit.rs`, `client/host-server/src/edit.rs`

- **cell 配信に ≤1Hz のキーフレームを足し、keyframe と lod の「占有 id 集合の差分 → put / remove 計画」を 1 つの純関数 `plan_cell_roster_diff` に寄せた（新規・x0107 / x010c）** `+2`
  > `CELL_KEYFRAME_MIN_INTERVAL = 1s` と「試行」単位のレートゲート（`publish/cell.rs` L27-28, L127-130）。空 delta の Room put を keyframe の運び役にするときも占有チェックで二重計画を避ける（`publish/room.rs` L400-407）。差分計画は Zenoh I/O から切り離され、upsert / exit remove / 空いたセルを 1 テストで確かめる（`publish/mod.rs` L138-152, L201-）。Unreal Replication Graph の定期的な関連性再評価に当たる回復網が、Alchemy の封緘セル配信の上に入った。
  > 対象ファイル: `client/host-server/src/network_worker/publish/`

- **`sim.rs` / `network_worker.rs` を `sim/{epoch,mvcc,grab,resume}`・`network_worker/publish/{room,cell,lod,coalesce}` に分割（新規・x010c）** `+1`
  > `sim/mod.rs` は 3442 → 2413 行（うち L510 以降はテスト）、`network_worker/mod.rs` は 1752 行（L352 以降テスト）。Spatial Interest の中核を純関数で単体テストできる形になった。
  > 対象ファイル: `client/host-server/src/sim/`, `client/host-server/src/network_worker/`

### client/app（体感・描画・UI エンドポイント）

- **検証失敗 discard / 明示 Leave / XR 統合描画、`client/trust` 共有、gen/rev ロックと署名チェーン、`main.rs` 分割と hot switch、placeholder / JWKS / 自動更新 / surface 選択 / デコード前 BLAKE3、ToS・DACL・Leave 順序・サブリレー非化、HostSupervisor、GLB 予算、epoch probe、Epoch → SceneGpu、Worlds 導線、資格情報 broker、OS vault、KeyStale 無停止、Spatial Interest client 側、手元予測と jitter、Desktop のイベント → コマンド、Room タブ、Spatial Lens（継続）** `+67`
  > 前回の 19 項目を据え置き。kick の UI 導線（`dash/room.rs` L270-310・`world_api.rs` L262-280）が入ったが、sub 手入力で参加者一覧が無いので加点しない（提案参照）。
  > 対象ファイル: `client/app/src/`

- **`alchemy-ui-core` を Dash 非依存・決定的（壁時計 / 乱数 / I/O なし）・`wasm32` ビルド可の独立クレートにし、CI で wasm ビルドとサイズ予算を検査する（新規・x00f7〜x00ff）** `+3`
  > 「同じ view 入力 → 同じ PaintList / HitList」「view 後の色はポインタ状態の純関数で、ポインタ移動で view を再実行しない」を保証し、Dash のページ・GPU・ファイル・スレッド・OS 時刻を知らない（`ui-core/src/lib.rs` L1-15）。`forbid(unsafe_code)`。`rust-ci.yml` の `ui-core-wasm-check`（L155-180）が ui-core / ui-text を `wasm32-unknown-unknown --release` でビルドし rlib サイズを記録する。層間インターフェース原則（固有概念を下位層に漏らさない）を、Web 展開（Step 3）の前提ごとゲート化した。egui / Bevy UI より小さいが、即時モード UI の「決定的 view + 色解決の分離」を正しく選んでいる。
  > 対象ファイル: `client/ui-core/src/`, `.github/workflows/rust-ci.yml`

- **`alchemy-ui-text` を「常駐 MSDF / raster アトラスを `include_bytes!` で同梱（実行時フォント I/O なし）+ feature `tier2` で CJK 動的アトラス（フレーム固定で発行済み UV を書き換えない）+ 禁則処理」に分けた（新規・x00f9 / x00fe）** `+2`
  > tier2 無しなら fdsm もスレッドも使わず wasm 安全、tier2 では cosmic-text / etagere の LRU を使い、パック途中の退避で既に出した UV が壊れないよう frame-pin する（`ui-text/src/lib.rs` L1-15）。行頭 / 行末禁則（`line_break.rs`）まで入っている。新規依存は 4 つとも承認日とライセンスを `Cargo.toml` に記録（L31-41）。
  > 対象ファイル: `client/ui-text/src/`, `client/Cargo.toml`

- **AOI が動かない間も Moore（+lod）外の古い entity を定期 prune し、cell の取りこぼしで遠方ゴーストが残らないようにした（新規・x0107）** `+1`
  > `aoi_periodic_prune_due`（`bus/frame.rs` L426-436）と Interest スレッドでの定期 sweep（L1292-1296）。prune は pose だけを触り、near の jitter クロックを進めない（L553）。mid-band の remote `user_root` は lod Moore 内なら残す（L487-)。
  > 対象ファイル: `client/app/src/bus/frame.rs`

- **PendingLocalOps + Error Smoothing を「Published / `EpochSnapshotPair` の Arc を決して書き換えない表示専用の補正」に限定した（新規・x00e6 / x00f1）** `+1`
  > Keep / Blend / Snap の 3 段と、teleport / Snap でエントリを消して Epoch / GPU 経路に戻す設計（`pending_local_ops.rs` L1-31）。予測が権威スナップショットを汚さない、という Ring3 の読み専用境界を守っている。
  > 対象ファイル: `client/app/src/pending_local_ops.rs`

---

## 技術評価層 — 転送・公開エッジ

### relay-server / edge / relay-agent

- **zenohd ACL の非対称化・WAN の TLS + mTLS + deny + role CN・relay-agent の bounded 化と CSR 専用・Allocation 検証と主体別 throughput・`/internal/*` 404・Tunnel 手順・`zenoh-connect` 共通化・`TRUSTED_PROXIES`・`ureq`・新キーの明示列挙（継続）** `+26`
  > 前回の 6 項目（+9 / +12 / +2 / +1 / +1 / +1）を据え置き。当日 relay-agent 32 tests・fmt / clippy / deny 通過。
  > 対象ファイル: `relay-server/`, `relay-agent/`, `edge/`

---

## 横断評価層

### テスト戦略

- **WAN 実 host E2E、cargo-fuzz、ヘルメティック Compose E2E、auth の厚いテスト、Rust ユニット、relay-agent、adversarial / 汚染隔離 / 否定系 / 共有ベクタ / 時計注入、assets hermetic、world の権限否定系、assets VCS テスト、android クロスチェック（継続）** `+34`
  > 前回の 9 項目を据え置き。
  > 対象ファイル: `.scripts/`, `.github/workflows/`, 各 `test/`

- **新ワイヤ E2E: e2e-probe が既定本線の Moore cell を購読し、WAN で guest cell put 不達・guest `sim_state` 非受信、ヘルメティックで SpawnTicket 二重 claim 403 を確かめる（新規・x0108）** `+2`
  > 前回 -1 の「既定 client が購読しないキーだけを E2E が見ている」を、正系 + 否定系で閉じた（`e2e-probe/src/main.rs` L534-600、`smoke-compose-wan-e2e.sh` L266、`smoke-spawn-ticket-double-claim.sh`）。lod / edit 未検査と突合スクリプト未配線は weaknesses で -1。
  > 対象ファイル: `client/e2e-probe/src/main.rs`, `.scripts/smoke-compose-wan-e2e.sh`, `.scripts/smoke-spawn-ticket-double-claim.sh`

- **テスト規模の伸び: client workspace 708 → 1113・world 232 → 250・assets 240 → 249・auth 134 → 143・protocol 124 → 125（格上げ）** `+1`
  > 当日実行で全件 0 failures。client workspace の内訳は app 503・host-server 295・shared-sim 236（+2 ignored は時間計測）・trust 21・ui-core 18・ui-text 17・zenoh-connect 15・vcs-store 7・e2e-probe 1。shared-sim には `#[ignore]` の n = 1024 / 4096 時間計測が入り、CI SLA にしない方針も明記（`spatial.rs` L5-9）。
  > 対象ファイル: `client/`, 各サービス `test/`

### 可観測性

- **6 プロセスの loopback Prometheus・`jti` 相関・auth 構造化ログ・host 周期カウンタ、3 サービスの `/ready`（継続）** `+10`
  > 据え置き。

- **host tick と zenoh-input の処理時間を計測し、周期ログに cell / lod の ok / fail / skip を並べた（新規・#321）** `+1`
  > `host_loop.rs` L933 の周期行に `cell_ok / cell_fail / cell_skip / lod_*` が並び、soft-fail 経路の劣化がログだけで見える。
  > 対象ファイル: `client/host-server/src/host_loop.rs`, `client/host-server/src/metrics.rs`

### エラーハンドリング

- **anyhow + context / タグ付きタプル・ストレージ障害と不存在の分離・CAS 失敗の意味別ステータス・`FallbackController` の表・edit reject 理由と tip 非巻戻し（継続）** `+9`
  > 据え置き。kick 系の新エラー（`:sub_denied`）も `FallbackController` の表に 1 行で入っている（`fallback_controller.ex` L40）。

### 変更容易性・保守性

- **モジュールごとの Guarantees / Non-guarantees・`shared/alchemy_*` 共有・shared-sim 単一正本・protocol ゲート・`undocumented_unsafe_blocks = "deny"`・依存追加の承認日記録（継続）** `+14`
  > 据え置き。当日の弱点 4 件のうち 3 件（Dispatcher 以外）は、該当モジュールの非保証欄を読むだけで見つかった。正直な非保証は引き続きこのプロジェクトの最大の保守資産。新しい `windows` 依存（`client/app/Cargo.toml` L47-52）も承認日付き。

### 開発者体験（DX）

- **README → compose → cargo run、`ci.sh` 単一入口、relay-agent / shared を含む `ci.sh all`、Windows ネイティブ完走（継続）** `+10`
  > 据え置き。README の必ず失敗する smoke は削除された（`.scripts/smoke-rapier-host.sh` 不在・README L111-121）。auth / world の状態依存失敗は weaknesses で -1。

### セキュリティ・配布可能性

- **Untrusted host 前提の信頼チェーン・依存脆弱性管理と入口防御・Windows ZIP 自動化・loopback IPC・`forbid(unsafe_code)` の CI 強制（継続）** `+18`
  > 据え置き。`forbid-unsafe-roots` に `ui-core` / `ui-text` も追加された（`rust-ci.yml` L117-150）。IME ブリッジの `unsafe` 12 箇所にはすべて `SAFETY:` コメントがある（`ime_bridge_win.rs`）。

### プロジェクト全体設計

- **自己改善サイクル・trust-boundary の継続保守・保証表とコードの一致・4 階層マルチライセンス・クローズ状況追記とパスフィルタ CI・launcher 退役・Spatial Interest の意図的停止（継続）** `+22`
  > 据え置き。前回まとめのマイナス 11 行のうち 9 行がコード上で閉じ、2 行が部分解消（総合レポートの回帰表）。

- **host の計算正当性検疫（Spot-Check）を「不可能」と判断し、「ライブは host を信頼・ルーム外へ波及する操作は world が検証・client は常に自衛」の三層に信頼境界を引き直した（新規・当日メモ）** `+2`
  > `host-verifier-abandon-redesign.md` は、署名が証明するのは出所までであること、XPBD の再実行検算が非決定性とコストで成り立たないこと、統計ヒューリスティックは保証にならないことを挙げ、Resonite / VRChat の実態と並べて B 案を選んでいる。そのうえで「やらないこと」に「検疫を諦めたことを理由に署名検証・Room Token・ManifestSeal・decode 上限を弱めること」を明記し、guardrails と矛盾しない。`host-handover-no-rejoin.md` も「0 秒移譲は world の直列化と原理的に両立しない」と protocol 側を正にして体験目標を置き換え、overview を同日に直した。目標を盛るのではなく、実装の安全原則に合わせて目標を削る判断ができている。コードは未着手なので +2 に留める。
  > 対象ファイル: `.workspace/roadmap/memo/host-verifier-abandon-redesign.md`, `.workspace/roadmap/memo/host-handover-no-rejoin.md`, `.workspace/0_doc/architecture/overview.md`
