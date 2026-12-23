# Trust boundary（脅威モデル）

> **正本**: 本ファイル  
> 関連: [overview](overview.md) · [protocol](protocol.md) · [relay-server](relay-server.md) · [wt-gateway](wt-gateway.md) · [client](client.md) · [auth-server](auth-server.md)  
> **assets 深掘り**: [assets-threat-model.md](assets-threat-model.md)（CAS / Quota / BlobGrant 手口×対策）

目的: **未認証の publisher が各経路に到達したとき、誰が何を防ぐか**を一箇所に固定する。  
「保証しない」一覧の繰り返しではなく、**脅威 → 防御責任 → 非保証**の対応表とする。

方針メモ: [host-verifier-abandon-redesign.md](../../roadmap/memo/host-verifier-abandon-redesign.md)（B 案）。

## 三層の保証（B 案）

前提: 悪意ある host・悪意ある参加者は常に居るものとして設計する。境界は「永続か否か」ではなく **ルーム外へ波及するか**。

| 層 | 保証する | 保証しない |
|:---|:---|:---|
| **host（ライブ）** | 署名 + `host_sub` による出所追跡（否認不能）。編集レーン（12 種 op＋原子バッチ）の Dual-auth / SoftLease / 保護ロック / サブツリー ACL / `op_chain_hash` 畳み込み。Dual-AST Ring1→`EditCommit`（`FormulaRoot` / `Logic` 最終書込アクターまたは有効区画所有者を基点に保護ロック・サブツリー ACL・SoftLease・`ContextRadialRoot` 本人限定を fail-closed 評価）・Ring2 揮発＝`visual_overrides`（Light/Emissive）＋ transform delta（別経路） | **ライブ Frame / 物理（AVBD・XPBD）の正しさ・host メモリ改ざんの検出**（Frame Spot-Check は追わない）。**Logic 駆動 Ring2 揮発オーバーライドの ACL 適用・Formula の許可 ComponentKind / field 帯スキーマ固定・`logic_authors` の永続化／Handover 引継ぎ**（セッション内メモリのみ；未記録時は非 `Privileged` フォールバック） |
| **world-server（波及）** | Save / overlay / scene entries / 所有権・付与などを **既存 HTTP 門番**（schema・finite・ManifestSeal・サイズ・SpawnTicket・writer ACL・duplicate 出所・`components` 全置換）で検証。Save の正本 despawn は `World.Verifier.verify_ripple/3`（既定 `DefaultRippleEngine`・**owner のみ canonical despawn**） | 公開ルームで任意 host が誠実であること・ライブ改ざんの自動 BAN・Save 以外の `verify_ripple` 結線・**world 側での `op_chain_hash` 照合**（連鎖検証は host/client の EditCommit / catchup / snapshot） |
| **client（自衛）** | 悪意 host でもクラッシュしない（decode 上限・generation/revision ゲート）・自分のアカウントと資産を失わない。`EditCommit` catchup の署名・連続性・`op_chain_hash` 照合。端末保存資格（`RefreshVault`・Remember Me）とローカルブロック（`voice_blocks.json`）・前回入室参照（`onboarding.json` `last_rooms`、`v1:blake3(operator_id \0 user_id)`＋`world_url`、資格・Room Token 非保存、再訪時は現在カタログ照合＋明示操作でのみ Join · s-990）を `(auth_url, operator_id)` / `(operator_id, user_id)` 境界へ拘束し、保存済み資格の自動送信前に Auth/World の公開 `GET /api/v1/operator` をリダイレクト禁止・3 秒タイムアウトで照合して不一致・未確認・障害を区別（s-966）、対話起動の非同期 Remember Me 復元ではワーカーを読み取り専用評価に閉じ `(generation, auth_url, world_url, auth_work_epoch)` と終了フラグ照合で手動入力・接続変更・ログアウト・終了後の遅着結果と Vault/設定/認証状態の副作用をすべて拒否（s-974）、さらに `/me` の `operator_id` 不一致検知時は資格の自動再送と旧データ再関連付けを停止（s-965）。ワールドカタログの遅延サムネイル（s-992）はサインイン済み可視カードのみを対象とし、接続中 `assets_url` と整合する `alch://` blob 参照以外の任意外部 URL を HTTP 送信前に fail-closed 拒否（Bearer 漏洩・IP プローブ防止）、バイト上限（512 KiB）・`blake3` 照合・ヘッダ寸法事前検証（最大 1024 px / 1M px）・キャッシュ上限（32 エントリ / 512×512 GPU アトラス）を厳守し、接続変更・ログアウト・会員切替で `scope_epoch` 更新＋RAM/GPU ゼロクリアして別カード・別会員への残留を防ぐ | host 経由で届く他者表現の真正性。**受理 `EditCommit` が人の Proposal 由来か Dual-AST Ring1 由来かの区別**（いずれも host 署名）。DNS / ドメイン所有権の機械的検証、`assets-server` との接続前照合（後続課題）。任意の外部 URL からのサムネイル取得 |

## 信頼境界の図

```mermaid
flowchart TB
  subgraph untrusted [Untrusted bus]
    ZenohBus["Zenoh keys\nmanifest / frame / presence\ninput / edit / sim_state\nalive / snapshot / host_control"]
    HttpEdge["HTTPS edge\nauth / world / assets"]
  end

  subgraph appLayer [Application verification]
    Host["host-server\nRoom Token + session\nfinite / Grab gate"]
    Client["client\nhost_sig + world_seal\nattestation + Frame gate"]
    World["world-server\nRoom Token 発行・seal"]
    Auth["auth-server\nUser JWT"]
    Assets["assets-server\nBearer + Quota + CAS"]
  end

  ZenohBus -->|"fake input / EditProposal"| Host
  ZenohBus -->|"fake frame/presence/manifest/EditCommit"| Client
  ZenohBus -->|"fake sim_state"| Host
  ZenohBus -->|"fake host_control"| Host
  HttpEdge --> Auth
  HttpEdge --> World
  HttpEdge --> Assets
  World -->|"scene + seal"| Host
  Auth -->|"access JWT"| Client
```

**原則:** zenohd は JWT を見ない（[relay-server](relay-server.md)）。WAN では **world** が CSR から短命 mTLS を署名する（互換として **Relay Agent** が Allocation Token を検証して発行してもよい）。zenohd は同一 client CA で検証し、role CN + **キー族 × 非対称 put + `declare_subscriber` egress** ACL（第1壁）で未認証 peer と Guest の sim 偽装 put を弾く（Host→Guest: Guest **put egress** + Host **`declare_subscriber` egress**；Guest→Host 連続 Intent: Guest **put ingress** + Guest **`declare_subscriber` egress** on input；Guest sim **put ingress** は deny）。部屋の**機密性**は **Room 鍵 AEAD**（第2壁）+ アプリ署名。`wire_cap` はキー式ルーティング用であり、WAN ACL のワイルドカード購読では**トピック名として列挙されうる**（秘匿を保証しない）。transport TLS alone は盗聴耐性であり、なりすましの唯一の防御ではない。送信元 IP allowlist は任意硬化であり保証しない。

## Web Guest / WebTransport Gateway（設計方針）

> **現行の実装範囲**: world guest `/tokens` の WT ticket + `wt_endpoint` 発行、`wt-gateway` の 1-RTT 制御 Stream 認証・T1 有界セッション・`HeartbeatMiss` 解放・loopback internal HTTP revoke（`session_revoked`）・`KIND_LEASE_RENEW` + `session_sk` PoP 無停止リース更新・同居 zenohd への Narrow Join（`input` / `manifest` / `snapshot` / `frame`）・本番 bin `alchemy-wt-gateway` と Compose 拠点イメージ、`relay-agent` の案 A′ `POST /v1/wt/allocate`、`client/web-guest` の S0 入室・CSP/Trusted Types 静的入口・Wasm 検証（Windows 専用 Compose での実 Host 往復含む）まで実装済み。詳細は [wt-gateway.md](wt-gateway.md)（設計メモ: [`web-guest-transport-auth-design.md`](../../roadmap/memo/web-guest-transport-auth-design.md) / 分割計画: [`web-guest-slice-plan.md`](../../roadmap/memo/web-guest-slice-plan.md)）。  
> **主な非保証**: 認証完了と revoke のレースで漏れた瞬間接続、durable revoke outbox、Gateway `OriginAllowlist` への反映・一致検査の自動化（運営設定の責任）、ブラウザ `navigator.locks` の静的シェル結線、本番 Wasm 配布・Chrome CI、長時間接続や Host 交代をまたぐ自動復帰、オープンリレー／CDN エッジ配備。

ブラウザ Guest は zenohd へ直接 mTLS しない。代わりに **WebTransport Gateway**（当面は公式またはワールド運営者の**強信頼**ノードのみ。**zenohd と同居**し CDN エッジには置かない）が第1壁を代行する。

**連合向けの役割分離（妥協しない中核）:**

| 役割 | 誰 | 備考 |
|:---|:---|:---|
| **部屋の権威** | world | WT ticket / Room Token / `room_key` / JWKS を発行。入場証明の根 |
| **輸送の門番** | 当該 zenohd 拠点の **relay-agent（拠点 CA）** | 証明を JWKS で検証してから短命 mTLS を署名。オープンリレーの一般形 |
| **同一運営ショートカット** | world 直接 mTLS | native 互換として残してよい。**Web allocate をここへ寄せない**（部屋権威と拠点 CA の再結合になる） |

| 層 | Web Guest 経路での役割 |
|:---|:---|
| **Gateway（準信頼エッジ）** | world 発行 WT ticket（`aud` = 当該 Gateway URI）を **1-RTT（制御 Stream）既定**で検証し、guest mTLS 秘密鍵をプロセス内で保持して zenohd へ接続する。**1 WT = 1 mTLS = 1 部屋 `allowed_prefix`**。ciphertext 中継。User JWT / Room Token / `room_key` / session 秘密鍵は扱わない。リース更新は制御 Stream PoP のみ（access JWT 非依存）；成功時は WT を維持したまま mTLS を差し替え |
| **relay-agent（allocate・案 A′）** | Gateway は **`POST /v1/wt/allocate`** に CSR と WT ticket（＋ binding `room_id`/`wire_cap`、任意 `lease_renew`）を同梱して渡す（**Gateway 向け／loopback 想定**；公網直叩きを想定しない）。relay-agent が world JWKS で ticket を検証し protocol claim（`room_id` / `wire_cap` / `role` / `aud`）と要求の一致を確認してから **拠点 CA** で短命 guest cert を署名する。**無 ticket / 改ざん / 他 `room_id` では署名しない**。`lease_renew=true` 時は `exp` 切れでも `now < renewable_until` なら再署名するが、**当該 agent 上で既に初回 allocate 済みの `jti` に限る**（未予約 jti の renew は拒否）。`session_sk` PoP は Gateway 制御 Stream が担う（agent は PoP を見ない）。role CN は WAN ACL 互換の `alchemy-guest`；`sub`（とあれば `spk_hash`）は Subject `UID` / `serialNumber` と応答・監査ログ（`ticket_jti`）へ。ネイティブ Allocation `POST /v1/allocate` は別維持（Web 経路の抜け穴にしない）。**Web の署名実行点は agent**（部屋権威≠輸送 CA） |
| **第1壁（zenohd）** | 従来どおり JWT 非解釈。Gateway が出した guest CN + ACL |
| **第2壁（ブラウザ）** | Room AEAD と Host Frame/Snapshot の署名を Wasm で検証。WebCrypto は同一 Origin の World JWKS で ManifestSeal / Host attestation を確認し、非エクスポートの session 鍵で Intent を署名する。bind の Room Token は暗号文に含まれ、Gateway は解釈しない。Host ACK も検証済み Frame のみ使用 |
| **ワイヤ正本** | WT ticket claim・制御フレーム・kind／`protocols` の定義とテストベクタは **`protocol/`**（Web 専用方言禁止） |

**保証する:** Gateway が第2壁の鍵を持たないこと；ticket 検証前に Zenoh 代行を開かないこと；**無 ticket allocate をしないこと**；テナント間で prefix 外のバイトを混ぜないこと（設計上）；**部屋権威と拠点 CA の分離が Web 経路で崩れないこと**。  
**保証しない:** Gateway プロセス侵害時の、**既に提示済みの有効 ticket 範囲内**での接続メタ・タイミング・偽 ciphertext 注入・DoS（第2壁は平文を守る）。侵害時の爆風は「端末1台」より広いため、当面オープンな第三者リレーを案 A′ の Gateway にしない。オープンリレー運用・課金・S2S JWKS 連合の本実装。  
**ネイティブ client** の第1壁（端末＝client プロセスが mTLS 鍵を持つ）は本節の対象外で従来どおり。「端末」と「Gateway 上の代行セッション」を混同しない。

## Zenoh キー × 脅威 × 防御

| Zenoh key 族 | 偽 publish の被害 | 現状の防御 | 保証しない |
|:---|:---|:---|:---|
| `…/input` | なりすまし操作・物理発散・巨大 payload・他 room 平文盗聴 | **WAN:** mTLS guest CN + role ACL；**Room 鍵 AEAD**（開封失敗は discard）+ host: Room Token（bind）+ **`cnf.spk`==`session_pub`** + Ed25519 session + `is_finite` / magnitude / Grab 開始距離 + **hold aim/offset クランプ**（`MAX_GRAB_HIT_DISTANCE`）+ **decode 上限** + **Intent rate**（soft-global + per-`session_pub`）+ JWKS **hard stale** | 帯域上限；同一鍵の後勝ち rebind；端末秘密鍵窃取；Intent strike；未 bind steady の Ed25519 洪水；失敗 JWT 洪水での soft-global 枯渇；LAN tcp（ACL オフ）；`wire_cap` 秘匿 |
| `…/frame` | 偽描画・NaN・巨大 payload・他 room 平文盗聴・クロスプロトコルリプレイ | **Room 鍵 AEAD** + **FlatBuffers `FrameDelta`**: 長さ下限/上限（`72..=MAX_FRAME_BYTES`）→ 8B ドメインタグ `"ALCHFD01"` 一致 → 外側 64B Ed25519 `host_sig` 検証（Manifest `host_pub`・Verifier 前に実施）→ `file_identifier "ALFD"` + `flatbuffers::root_with_opts`（明示 `VerifierOptions`・`root_unchecked` 禁止）→ `decode_limits`（件数・`holder`）・finite・非ゼロ quat・tick ゲート | 確実配送 ACK；`wire_cap` 秘匿；旧ピン（Protobuf デルタ）との同時運用 |
| `…/frame/cell/*` | 同上 + 未許可 put/sub | Room AEAD 同契約 + WAN ACL 明示（`frame/**` 禁止；guest sim put は deny）。host は非空セルへセル別密封 soft-put（seal/put soft-fail）＋境界横断・despawn の旧セル removes。同一 tick 多 cell 合流。client 既定は Moore per-key ≤27（Room frame 非購読；Interest enter→Room snapshot；exit prune；自アバター手元予測）。`cell/*` は本線外。`ALCHEMY_ROOM_FRAME=1` で Room のみ | cell put 到達；dual-publish 停止；フルメッシュ廃止；既定本線としての `cell/*`；Moore `|` union 配送；AOI 外の連続可視；同一キー環拡大での間引き（LOD 案 A） |
| `…/frame/lod/*` | 偽中距離粗位置・未許可 put/sub | Room AEAD 同契約 + WAN ACL 明示（`frame/**` 禁止；guest sim put deny）。host は occupied user_root のみ ≤5 Hz LodCell soft-put（seal/put soft-fail）。client は LodCell Moore ≤27；**near（cell）優先**で lod 上書きしない | lod put 到達；lod 専用 snapshot；描画 LOD / ボーン；CCU 天井拡大；dual-publish 停止 |
| `…/audio/*` | なりすまし音声・キー式セグメント偽装（任意 guest が任意 `…/audio/{sub}` へ put 可）・他 room 平文盗聴・音声 DoS | **WAN ACL:** `…/audio/*` のみ host / guest 双方に `put`・`declare_subscriber`（ingress/egress）を明示許可（`room/**`・`audio/**` 禁止；guest の sim キー put ingress deny は不変）。zenohd は Storage なしの純粋なオンメモリ中継。**Room 鍵 AEAD**（`AeadKind::Audio`）+ 送信者 Ed25519 署名。送信者の `session_pub` は Presence `PresenceAssignment.session_pub`（host が検証済み `cnf.spk` を `host_sig` 付きで配信）。client は `sub → (entity_id, session_pub)` を保持。**受信門番:** Fast Discard・予算・live 鍵 AEAD・キー式 sub の Presence `session_pub` 検証・replay・ミュート再照合。**通報検証:** world がクリップ署名と監査発行行を照合。Compose 負荷・遅延は [x0154 Phase 2c](../../roadmap/slices/x0154-client-voice-report-ui-and-wan-e2e.md#phase-2c) に記録（閾値ゲートではない） | **ライブ送信者帰属は host 信頼**（Presence の `host_sig` は world による送信者認証ではない）；キー式セグメントの真正性（署名で担保）；CN 単位 ACL は入室資格・退室・キックを判定せず、ルーム間のトラフィック分離・帯域隔離を保証しない；Room 鍵は host ロールにも配られ ACL で購読可能なため、改造 host による復号は防げない（正規 host-server が処理しないこととは別）；`wire_cap` 秘匿；**低遅延／口→耳 SLA**（現行 `tls/` TCP の HoL；Compose 合成値は公開 SLA に使わない）；距離カリング（全員が `audio/*` を購読）；**Frame 併走の空間同期影響**（音声バスのみ計測）；実マイク／実 HMD |
| `…/presence` | 偽スロット・偽退室表示・旧 Presence replay・他 room 平文盗聴 | **Room 鍵 AEAD** + client: pin + `host_sig` + generation/revision ゲート + **decode 上限**。`session_pub`（32B）は host が bind 検証済みキーのみ載せ（空＝未告知）、client は 32B のみ採用 | Presence の world 署名；`wire_cap` 秘匿；改造 host による偽 `session_pub` |
| `…/manifest` | 改ざん配置・偽 host_pub・旧 seal replay・同一 gen 鍵すり替え・巨大 payload・**他 room 平文読取** | **WAN:** mTLS + role CN キー族 ACL（guest は sim **put ingress** deny・**put egress** allow）+ **Room 鍵 AEAD**（`wire_cap` はルーティングのみ）；`world_seal` + HostAttestation + **`(generation, revision)` 単調ゲート** + **同一 gen 内 `host_pub` 固定**；失敗は **discard**；**decode 上限** | UGC 編集 ACL；完全な handoff UX；二重 host の generation フリップフロップ；LAN tcp（ACL オフ）；トピック名秘匿 |
| `…/alive` | 偽 Delete で退室 | host: liveliness を検証済み jti に紐付け | WAN liveliness ACL |
| `…/snapshot` | 偽全置換・巨大 payload・他 room 平文盗聴・連続 query による host `live_edit` 占有 | **Room 鍵 AEAD**（`AeadKind::Snapshot`）+ Protobuf `RenderFrame` 内側 `host_sig`（`frame_signing_bytes`）+ finite / 非ゼロ quat + **decode 上限**で適用（30Hz `…/frame*` の FlatBuffers 外側署名エンベロープとは独立）。tip（`scene_rev`）キーの `SceneSnapshot` 1 件キャッシュ（同一 tip は `live_edit` 非占有・COW ロック外再構築）+ 任意 `SnapshotQueryRequest.session_pub`（不正 plaintext は `reply_err`）/ 匿名 soft トークンバケット（per-pub 行 ≤256・満杯時は新規 pub 拒否で匿名へは落ちない）；Interest 進入は watermark が Frame tip より遅れているときだけ `…/edit_log` catchup を先行 | queryable 認証の別チャネル；`session_pub` の Ed25519 証明（soft 公平性のみ）；`wire_cap` 秘匿；pose roster は 30Hz `snapshot` Mutex から毎回マージ |
| `…/edit` | 偽 tip / overlay・spawn 状態・Save UI；鍵漏洩時の ciphertext 注入・DoS | **WAN ACL:** guest の `…/edit` put ingress 可（Proposal/Commit をキー族で区別しない）。**host:** `EditProposal` のみ受理（開封前封筒上限 Input 級 32 KiB + Room AEAD kind + session Ed25519 + Dual-auth［Privileged＝host sub または `owner_sub`、CoEditor＝`role=editor` または `co_editor_subs`］+ 単調 `control_seq` + SharedControlRate 8/10s）+ 保護ロック（`SCENE_FLAG_LOCKED`）+ サブツリー ACL（`EDIT_SCOPE_OWNER_SUB`）+ SoftLease；正当な `EditCommit` 公開者は host（`op_chain_hash` / `host_epoch`）；Spawn は SpawnTicket・Save は world HTTP；reject 時 tip **非巻戻し**。**`…/edit_log`:** 増分 catchup（リング ≤256・範囲外は `snapshot_required`）。**client:** 改ざん `EditCommit` は AEAD kind + `host_sig` で discard；catchup は署名・連続性・`op_chain_hash` 照合。op 別表は下節 | put 到達＝accept；ACL による Commit 種別拒否；apply 失敗後の `control_seq` 進行；**world 発行 `editor` role / `co_editor_subs` の本番付与**（経路は実装済み・付与は未配線）；router QoS；overlay クラッシュ永続 |
| `…/edit_log` | 偽 catchup・旧 tip 植え付け | **WAN ACL:** `config.wan*.json5` が `…/snapshot` と同型の最小権限（host `declare_queryable` / `reply`・Router→host `query`・guest `query` / `reply`；guest `put` ingress は deny）で `…/edit_log` を明示許可し、WAN E2E（`trust-probe`）で欠落→増分 catchup 収束と guest `put` 拒否を固定。**Room 鍵 AEAD**（`AeadKind::EditLog`）+ host queryable；要求 ≤256B；credential hard expiry 後は `reply_err`；各 `EditCommit` が単独 `host_sig` + `op_chain_hash`；リング ≤256・応答バイト超過は `snapshot_required`；client は連続 `scene_rev` と tip hash を検証 | 連続 query レート；リング外の履歴；world 永続の op ログ；`wire_cap` 秘匿 |
| `…/sim_state` | 計画 handover 時の偽 full physics / SceneStore / Dual-AST 植え付け | **WAN:** host のみ（guest put/sub deny）；queryable + Room AEAD `SimState`（`scene_snapshot` / `dual_ast_states`）；**1 MiB** + decode_limits；`protocol_pin` / `room_id` / `host_sig`；`PlannedHandoverBundle` quarantine（finite・Dual-AST 状態）；交代時は `ALCHEMY_EXPECTED_OP_CHAIN_HASH`（env 受信）を照合（tip 進行時は Planned/Crash とも必須）；Planned で `scene_snapshot` 欠落は起動停止；CrashPromote は `select_best_crash_scene_candidate` 経由で昇格；client 未購読 | 連続 query レート；world HTTP 永続と HostSupervisor による env 注入の本番結線；生存ピア複数候補の収集；crash 完全復元・`drot`；鍵漏洩下の秘匿；旧 `host_pub` 自動調達 |
| `…/host_control` | 遠隔プロセス停止 | **既定オフ**。ローカル停止は client `HostSupervisor` の localhost IPC | WAN 上の無認証 Zenoh control |

キー式の一覧は [relay-server.md](relay-server.md) の MVP 表および protocol の `*_key` ヘルパ。

## 編集 op（12 種＋バッチ）× 発行者 × 検証 × 失敗時

`EditProposal.ops` は最大 `MAX_EDIT_BATCH_OPS=32`。専用 batch メッセージは無く、host `classify_ops` が次を振り分ける: (1) 空 / >32 → `OPS_COUNT` (2) ≤3 かつ同一 entity の `POS_X/Y/Z` → POS バッチ (3) 単一 op → 12 種のいずれか (4) それ以外 → 原子 `Batch`（許可: SetField / Reparent / Attach・Detach・SetComponentEnabled / Despawn / CreateNode。Spawn / Save / Duplicate / RestoreFromTrash / SpawnPrefab はバッチ不可）。失敗時は **tip 非巻戻し**の `EditCommit(accepted=false)`；`control_seq` は apply 前に確定（失敗後も進行しうる）。

**共通前段（全 op・`process_proposal` の実順序）:** `room_id` / `session_pub` 長不正 → `PAYLOAD` → 署名不正 → `SIG` → `classify_ops`（空/>32・不許可混在・重複 → `OPS_COUNT` 等。形状系は auth **前**）→ 未 bind / view-only / `control_seq` 後退 → `AUTH` → レート超過 → `RATE` → CoEditor の保護ロック／サブツリー ACL 拒否 → `AUTH`（下表の op 別理由に加えて適用）。

| op | 発行者（host 制御面） | 検証箇所 | 失敗時の挙動 |
|:---|:---|:---|:---|
| `spawn` | Privileged / CoEditor | **host** payload 形状（blake3 長・ticket 非空等）；**world** overlay POST で SpawnTicket 署名・消費（active host） | `PAYLOAD` / `AUTH`(403 ticket/writer) / `STALE_PRECONDITION`(409) / `WORLD` / `APPLY` |
| `despawn` | Privileged / CoEditor（ロック・サブツリー ACL・SoftLease；`ContextRadialRoot` 配下の削除は本人および `Privileged` モデレーション例外を許可） | **host** SoftLease/ACL；**world** overlay DELETE | `AUTH`(ロック/ACL) / `SOFT_LEASE` / `PAYLOAD`(overlay 欠落) / `WORLD` / `APPLY` |
| `reparent` | Privileged / CoEditor（`ContextRadialRoot` 配下は `Privileged` を含め本人のみ。外部エンティティの `ContextRadialRoot` 配下への取り込みは所有者本人を含め拒否） | **host** live（楽観 `expected_parent`・cycle・SoftLease） | 共通前段の `AUTH` + `NOT_FOUND` / `STALE_PRECONDITION` / `CYCLE` / `SOFT_LEASE` / `APPLY` |
| `set_field` | Privileged / CoEditor（`FLAGS` LOCKED 書込・`EDIT_SCOPE_OWNER_SUB` 書換は Privileged のみ；`ContextRadialRoot` 配下は `Privileged` を含め本人のみ、かつ `ContextRadialRoot` 配下での `EDIT_SCOPE_OWNER_SUB` 書換は全アクター禁止、`CoEditor` の `SetField` による `EDIT_SCOPE_OWNER_SUB` 後付けも拒否） | **host** live（`expected_value_hash`・ComponentSpec・SoftLease・`STATIC_MESH_ASSET_URI` の `alch://` 構文検証＋正規化と `STATIC_MESH_ASSET_URI`／レガシー `BLAKE3` 双方の部屋既出 `blake3` 照合で所有権ロンダリング拒否） | `OP_UNSUPPORTED` / `NOT_FOUND` / `PAYLOAD` / `STALE_PRECONDITION` / `SOFT_LEASE` / `AUTH` / `APPLY` |
| `save` | **Privileged のみ**（CoEditor は保護ロック検査で `AUTH`） | **host** → **world** `POST …/scene/save`（active host + `owner∪editor_subs`・packed CAS・`verify_ripple(:save)` で owner 以外の canonical despawn 拒否・duplicate 出所・任意 `components` 全置換・`StaticMesh` URI 構文検証＋既出/チケット確認済み `blake3` 出所検査） | `SAVE_FORBIDDEN`(403) / `SAVE_CONFLICT`(409) / `PAYLOAD` / `CYCLE` / `WORLD`；HTTP 422 `destructive_save_rejected` |
| `attach_component` / `detach_component` / `set_component_enabled` | Privileged / CoEditor（`ContextRadialRoot` 配下は `Privileged` を含め本人のみ。`ContextRadialRoot` マーカー自体の後付け・除去・無効化は全アクター禁止［`SpawnPrefab` 生成・`Despawn` 削除のみ］） | **host** live（owner・SoftLease） | 共通前段の `AUTH` + `NOT_FOUND` / `SOFT_LEASE` / `APPLY` |
| `duplicate` | Privileged / CoEditor（サブツリー LOCKED 含む） | **host** live（決定論的 ID remap・SoftLease） | 共通前段の `AUTH` + `NOT_FOUND` / `SOFT_LEASE` / `APPLY` |
| `create_node` | Privileged / CoEditor（親ロック・ACL） | **host** live（payload・ID 採番・SoftLease） | `PAYLOAD` / `NOT_FOUND` / `SOFT_LEASE` / `AUTH` |
| `restore_from_trash` | Privileged / CoEditor（`ContextRadialRoot` 配下への復元取り込みは所有者本人を含め拒否） | **host** live（TrashStore） | 共通前段の `AUTH` + `NOT_FOUND` / `SOFT_LEASE` / `STALE_PRECONDITION` |
| `spawn_prefab` | Privileged / CoEditor（prefab 内 LOCKED / scope owner prop は Co 制限；`ContextRadialRoot` を含む場合は `Privileged` 含めルートのみ有効・ルートのみ `EDIT_SCOPE_OWNER_SUB == editor_sub` 必須。子付与・他人 `sub`・マーカーのみは fail-closed 拒否） | **host** live payload；blake3 付き（および prefab 内 `StaticMesh` URI）は既出 `blake3` または **world**/assets の SpawnTicket 検証 | `NOT_FOUND` / `SOFT_LEASE` / `PAYLOAD` / `AUTH`(403) / `WORLD` |
| POS バッチ（≤3） | Privileged / CoEditor | **host** live（単一 entity の `POS_*`） | 軸重複 `OPS_COUNT`；他は `set_field` と同型（共通前段の `AUTH` 含む） |
| 原子 `Batch`（2..32） | Privileged / CoEditor | **host** live（snapshot＋LIFO ロールバックで 1 `scene_rev`） | 不許可 op 混在・同一 `(entity,component,field)` 重複は `OPS_COUNT`；途中失敗は全体 rollback + 当該 reject；共通前段の `AUTH` |

**権限の実装状態:** Privileged＝`role=host`∧`sub==host_sub` または `sub==owner_sub`。CoEditor＝`binding.role=="editor"` または `co_editor_subs`。world Room Token の role は現状 `host`/`guest` のみで、`co_editor_subs` の本番付与も未配線のため、**実効の編集者は Privileged にほぼ限られる**（判定コードと否定系テストは存在する）。world `editor_subs` は **Save / canonical scene 書込**の HTTP writer 門番であり、host 制御面の `co_editor_subs` とは別系統。

## HTTP 門番

| 経路 | 偽 / 不正リクエストの被害 | 現状の防御 | 保証しない |
|:---|:---|:---|:---|
| auth `/api/*` | 資格情報窃取・なりすまし JWT・不正な運営自己申告値（スキーム／ポート／IP／禁止先頭ラベル／片欠け）による誤認 | TLS（Tunnel prod）+ 認証フロー；release シード fail-closed；Social mutate rate limit；資格情報 HTTP 短長窓；運営設定（`OPERATOR_*`）は起動時 fail-fast 検証し、`GET /api/v1/auth/me` は認証済み応答にのみ自己申告 `operator` を返す（未設定時はキー省略・公認フラグなし・`jwt_issuer` 不変） | `/dev/*` を公網に出すこと；DNS / ドメイン所有権の機械的検証・公認フラグ付与；永続データ側の `operator_id` 起動時照合 |
| client → auth / world / assets / relay の輸送路（Custom 接続） | スキーム無し入力が平文 `http://` / `tcp/` に展開され、ログイン資格情報・`/tokens`・音声通報・Relay 接続が盗聴・改ざんされる | `prefs::operator::expand_custom`: スキーム無しの入力は **`https` / `tls` が既定**。`http` / `tcp` 既定を維持するのは `localhost`・loopback（`127/8`・`::1`）・LAN（RFC1918・`169.254/16`・`fe80::/10`・`fc00::/7`）の**リテラルのみ**（解釈不能な値は fail-closed で remote 扱い）。ユーザーが `http://` / Advanced で明示した平文は、純関数 `endpoint_is_cleartext_remote`（**許可リスト方式**: `https://` の URL・`tls` / `quic` / `wss` の Relay・リテラルの loopback / LAN のみ無確認。`http://` の remote・`tcp` / `udp` / `ws` の Relay・未知／崩れたスキーム・`@` / `%` / `\` を含む解釈不能なホストは検出）が検出し、Connect / Apply（Step1・Enter・Recent・Settings）を**同一画面・同一エンドポイントでの 2 回目の操作まで止める**（警告は Step1 の副題／Settings の Apply 直上に描画；確認は画面ごとに独立で、別画面の操作へは引き継がない。エンドポイント欄の編集で破棄）。Official は常に `https` / `tls` | DNS 解決後の判定（私的アドレスに解決されるホスト名・`*.local` は remote 扱い。LAN 平文は `http://` を明示する）；明示した平文の禁止（確認のみ・ブロックしない）；TLS 証明書の検証・ピン留め（HTTP / TLS スタックの責務）；**起動時の自動復元**（保存済みの Custom 接続は確認なしで再利用される。確認済みの平文 remote や remember-me の refresh も同経路）；CGNAT（`100.64/10`）等の VPN 内アドレスを LAN とみなすこと；環境変数（`AUTH_URL` / `WORLD_URL` / `ASSETS_URL` / `ZENOH_CONNECT`）による上書きの輸送路検査；IPv6 ゾーン ID 付きアドレス（remote 扱い） |
| world host-token HTTP | 漏えい Token 連打で seal Port / scene DB 増幅 | 操作別 IP + `room_id\|jti` rate limit + cnf.spk PoP | 検証前 jti の真正性 alone |
| world guest token / catalog | 短時間連打で token 発行・ACL 一覧を増幅 | `room_token` / `room_catalog` 短長窓（IP+user） | create / visibility / host-token 短窓 |
| auth `/internal/*` | S2S 門番の公網露出 | Tunnel ingress 404（`/dev/*` と同型）；LAN は `x-alchemy-internal-token` | Cloudflare Access |
| world Room Token / scene / seal | 不正入室・偽 scene；takeover host による canonical 改ざん | Bearer + host role + **cnf.spk PoP** + **PoP nonce 一回限り**（`{jti,nonce}` ETS・`exp=pop_ts+skew`）+ owner 系 + visibility ACL + **canonical scene は owner ∪ editor_subs** + **session_overlay**（host 交代/dormant で破棄+rev bump・atomic packed CAS）+ **takeover = owner ∪ eligible_host_subs** | Group ACL / Dash Permissions UI；overlay→canonical Save；署名 HostDelegation JWT；session 秘密鍵+Token 漏洩；world 再起動後の ETS 揮発；downstream 失敗時の nonce 解放 |
| assets GET/PUT | 容量食い・他人 blob 読み・Rug Pull / SSRF 等 | Bearer + Quota 原子更新；BlobGrant 台帳。GET は常時 Grant または PlaceRead（[assets-server.md](assets-server.md)）。**配置経路の所有権ロンダリングは下の SpawnTicket 行で閉じる**。詳細は [assets-threat-model.md](assets-threat-model.md) | PoP・Immutable Tag・access→Grant 本移設等（[assets-server-draft.md](assets-server-draft.md) / 脅威モデル目標列）；CAS 層 alone での配置バインド |
| SpawnTicket（assets 発行 → world 消費） | hash のみで scene/overlay や `StaticMesh` に他人 blob を置き PlaceRead 経由で読む（所有権ロンダリング）；外部 `alch://` authority への自動 HTTP GET による IP 露出・Bearer 漏洩 | **assets:** Grant 済み blake3 の RS256（`aud=alchemy-world-spawn`・TTL 60s・`jti`；`POST …/spawn_tickets`・`drive/take_out`）+ IP×sub RL。**world:** assets JWKS；`room_id`/blake3∈リスト；チケット `sub` が参加者；`(jti,blake3)` ETS 1 回；**`:scene_revision_conflict` のみ** claim 解放（overlay/scene entries・save `spawns`）。`World.PlaceHashes.from_scene/1` は `StaticMesh` コンポーネントの `blake3` も収集し、`Save`（`World.Rooms.Scene.Save` / `SavePatches`）および `host-server`（`SetField` / `Batch` / `SpawnPrefab`）で `StaticMesh` URI の構文検証と既出／チケット確認済み `blake3` 出所照合を行い未知 `blake3` 混入を拒否。**client:** `alch://` authority は省略または接続中 `assets_url` ホスト一致のみ許可し、未知外部ドメインは HTTP GET を行わずプレースホルダへ fail-closed | world 再起動後の ETS；チケット `sub`≠Room Token bearer 一致；既存 canonical 遡及；host 改造；外部フェデレーションノードからの実 HTTP 取得 |
| assets VCS push | 他人 repo への履歴注入；Grant 無し blob 参照；巨大/多量 object で Port・DB 飽和 | Bearer `…/vcs/…/negotiate` → blobs → `…/push`；**`owner_sub` のみ**；Port 検証；joining≤256・objects≤512・1 MiB/object・FF 有界；child Grant+CAS；ref CAS；IP×sub RL + 同一 sub 同時 push 1（PushGate） | fork/PR・clone/fetch；販売 Tag 不変；クラスタ横断 RL |
| world kick / `denied_subs` | 追い出し後の再 Token・takeover；委譲 host の lease/heartbeat 継続；キック後も旧鍵 AEAD grace で入力・配信が残る；**Web Guest が TTL まで WT 残留** | **owner** `POST …/kick`（または `PUT …/denied` 追加）: `denied_subs` + `room_key_epoch` を **1 CAS**（既 deny は idempotent・再 rotate しない）。対象が `active_host_sub`（live/claimed）なら同 CAS で dormant・lease/claim/overlay clear。Token 発行・takeover / handover accept・nominate・`renew_host_lease` / `ensure_active_host` / `authorize_host_role` / host-token 門番は deny で 403 `sub_denied`（または conflict）。host-role の `GET …/room_key_epoch` のみ `denied_subs` を返し、host ≈3s probe（または local IPC `KICK_EVICT`）で Presence reclaim + Intent session 破棄；deny 中は入力拒否。**Web:** kick/deny 成功後 `GatewayNotify.revoke` → Gateway `(sub, room_id)` を `session_revoked` で即 close（RoomBus/mTLS drop；best-effort・到達 SLA なし） | 既発行 Room Token JWT の**即時**失効（TTL；新 epoch AEAD は閉じ、host mutating は deny 再確認で止める）；**ネイティブ** mTLS 瞬時 revoke（従来 TTL）；shrink-only `PUT …/denied` での leftover claim 掃除；Moderator ロール；presence 実リスト UI；owner 以外 host の永続 deny；guest への deny リスト配信；`eligible_host_subs` / `editor_subs` からの kick 対象除去；probe/IPC 無しの**ネイティブ**サブ秒追い出し；Gateway notify の durable outbox |
| world content rating | 未成年が成人交流 / NSFW 部屋を一覧・直叩き入室（作成・show・takeover・handover / accept 含む）。JWT `age_tier` 欠落での素通り | JWT `age_tier`（auth 申告 `birthday` 由来）を world が読み、`"adult"` 以外は **fail-closed で minor**。minor × `adult_social` / `nsfw` は カタログ除外（SQL）+ Token / Allocation / show / takeover / handover / accept / create で **403 `content_rating_forbidden`**（owner 免除なし；show・Token・takeover は visibility ACL の後）。Proprietary ヒューリスティックは載せない | 実年齢証明・保護者同意（`age_tier` は申告ベース）；handover nominate の被指名者 tier；minor owner の owner-only 設定系；レーティング自体の秘匿（handover / accept の 403 種別は非参加 minor にも開示されうる）；JWT `age_tier` の TTL 内鮮度；発行済み Room Token の個別即時 revoke（昇格は `room_key` epoch 回転 + 再 Token の再ゲートで**新規発行**側を閉じる。昇格は stricter への一方向・owner のみ・`denied_subs` へは入れない）；**host 側 prev grace（≈ Token TTL）中の旧鍵による受信**（world 保証外・host 側作業）；昇格時の active host / lease 即時クリア；client UI；連合・P2P・監査 |
| client 未成年ゾーニング UI | 未成年の UI に成人交流 / NSFW 部屋が出る；成人でない作成者が成人レーティングを選べる | JWT `age_tier` を**署名未検証**で読み（`jwt_sub` と同じ信頼；`"adult"` 以外・欠落・不正トークンは **fail-closed で minor**）、minor にはカタログ行（`content_rating` が `adult_social` / `nsfw`）を出さない（未知値の行は world 同様 tier を問わず出さない）・作成 UI にレーティング選択を出さない・作成時は常に `all_ages` へ clamp。adult は Create パネルでのみ `content_rating` を選び `POST /rooms`（新規作成時）に載せる（他経路は `all_ages`；`age_tier` は token を持つ Desktop のみが書き XR は latch、選択は受信側が自 tier で再 clamp） | **UI は門番ではない**（SSoT は world AccessGate／UI 迂回・改ざん client は world が 403）；`age_tier` は申告ベース・実年齢証明ではない；UI tier の更新（ログイン / 起動時のみ・サイレント refresh では再読込しない。送信・カタログは毎回 token）；既存 Room のレーティング変更 UI（昇格 API は未配線）；`"minor"` を厳密な 13–17 と解釈すること；音声 DSP／近接シールド本体・P2P 本判定 |
| auth / world 利用規約バージョンゲート | 最新規約に未同意のまま入室（＝通話導線）へ到達；再同意が提示版と別の版として記録される；`tos_version` 欠落 JWT の素通り | auth は JWT に**同意済み** `tos_version`（`users.tos_version`）を載せ、検証時に**欠落・不正は 401**（`age_tier` と同型）。古い版でも auth には入れる（再同意 API に到達するため）。`POST /api/v1/auth/tos`（認証必須）は client が**提示した版**と `tos_agreed=true` を受け、公開版と一致した場合のみ `tos_agreed_at` / `tos_version` を更新して新 access JWT（refresh token なし・**提示された JWT の `exp` を超えず（残寿命が尽きていれば 401）、提示 JWT の `jti` は失効させる**＝セッション延長・並列複製・refresh ローテーション迂回にならない・同意済みの再送は DB 書込なしで冪等）を返す。不一致は **409**（最新版・版固定 URL を返し履歴は不変）なので A への同意を B として記録しない。world は `required_tos_version` と JWT `tos_version` を**文字列完全一致**で照合し、**未設定・空・欠落・不一致は fail-closed で 403 `tos_reconsent_required`**（Token / Allocation 発行・部屋取得より前＝部屋の存在を漏らさない・metrics `token_issue_errors_total` には計上しない／`room_token` rate limit バケットは通常どおり消費する）。匿名は `allow_anon_tokens` のときのみ通過。公開順は auth → world、ロールバックは逆順（[tos-version-publish.md](../manual/tos-version-publish.md)）。client は Desktop のみ `tos_reconsent_required` で規約 URL＋版を表示し、明示同意の後にだけ `POST /tos` を送る（自動再試行なし・同意後はユーザーが再 Join）。再同意待ちでも空ボディ音声通報口は閉じない | **既発行 Room Token の即時失効**（TTL 満了・次回更新で遮断）；規約全文のインゲーム表示；規約同意だけでの適法性・保護者同意；デプロイ前発行の JWT（`tos_version` なし）は再ログインが必要；同意履歴は最新 1 件のみ（版ごとの同意履歴は持たない）；XR 単独での再同意 UI（Desktop 側で行う）；登録（`POST /register`）は提示版ではなく**書込時点の公開版**を記録する（登録画面は版を提示せず、版束縛は再同意 API のみ）；Room Token 自動更新中に要求版が上がった場合の専用 UI；Stage 切替・課金の env 分岐 |
| world 音声経路門番 | 未成年・非相互フレンドの P2P 音声で IP が相手に露出する；`/tokens` に音声判定の外部照会（S2S）を足して障害点・遅延を増やす | `World.VoiceRouting.allow_p2p/1` を**唯一の判定点**とし、入力（`age_tier` 含む）に関わらず**定数 `false`**。`POST /api/v1/rooms/:room_id/tokens` 応答に `allow_p2p: false` を常時刻印し、全入室セッションを `relay-server`（`zenohd`）経由に固定する。`/tokens` に `AuthAccess`（フレンド照会 S2S）を**追加しない**（既存の visibility ACL の照会のみ）。client は `allow_p2p`（欠落は fail-closed で `false`）をセッション状態（`AuthGate`）に保持するが、音声 WAN は設定済み Relay への mTLS クライアント接続のみで、真値・Relay 切断・再接続失敗でも peer 接続・探索・平文へフォールバックしない | P2P トランスポート実接続と `minor`・非相互フレンド・S2S 失敗を見る本判定述語；改造クライアント同士が Alchemy 外チャネルで IP を交換すること；接続先の Relay / world からの IP 秘匿；実年齢証明（`age_tier` は申告ベース）；発行済み Room Token の `allow_p2p` 即時変更（TTL 内は発行時固定） |
| world 接続メタデータ監査ログ | 通報時に「誰が・どの部屋へ・どの `session_pub` / epoch で入室資格を得たか」を host 非信頼で照合できない；監査の名目で通話内容・鍵・JWT・IP が長期蓄積される | `POST /api/v1/rooms/:room_id/tokens` 成功時に `connection_audit_logs` へ**発行メタデータのみ**（`user_id` / `room_id` / `room_jti` / `session_pub_spk`（`cnf.spk`）/ `room_key_epoch` / `client_ip` / `client_port` / `content_rating` / `cert_fingerprint` / `allocated_at` / `expires_at`）を 1 行記録する。**記録に失敗した場合は資格情報（Token / Allocation / `room_key` / `mtls`）を含む成功応答を返さず 503 `audit_log_unavailable`**。401 / 403 / 422 / 404 では書かない。再発行（epoch 回転・TTL 更新・別 `session_pub`）は行を分け、時間窓照会は重なる**複数行**を返す。`client_ip` は信頼済み Proxy 境界で解決した値のみ（`AlchemyClientIp`：信頼されない peer の `CF-Connecting-IP` / `X-Forwarded-For` は無視）、`client_port` は直接接続でのみ記録し、信頼済み Proxy 経由は転送ヘッダの有無によらず `nil`（信頼外 peer が転送ヘッダを付けた場合も `nil`。本番 Tunnel では world にも `TRUSTED_PROXIES` が必須・[cloudflared README §5c](../../../edge/cloudflared/README.md)）。mTLS を同時発行した場合は `World.MtlsIssuer` が署名した証明書 DER の SHA-256 を紐付ける。照会関数（`World.Audit.ConnectionAuditLog.list_issuances/4` / `list_issuances_for_key/4`）と案件複写用 `report_snapshot/1` は帰属項目のみで、**IP・ポート・fingerprint は含めない**（`list_with_network_meta/4` のみが返す）。`World.Audit.ConnectionLogPurger`（GenServer・`:connection_audit_retention_days` 既定 90・tick `:connection_audit_purge_ms` 既定 1h）が 90 日超の行を有界バッチで `DELETE` する。`allocated_at` / `expires_at` は発行した Room Token 自身の `iat` / `exp` | 通話音声・チャット本文の収集；実際の入退室・同席・聴取の証明（発行実績であり接続実績ではない）；Zenoh 上の実パケット送受信有無；別プロセスが発行した証明書の fingerprint；Proxy が転送しない場合のクライアント TCP ポート（`nil`）；90 日経過後の復元・個別の法的保全手続き・通報に紐づかない延長保存；マルチノード間の厳密な単一パージタイマー（SQLite・単一 writer 前提）；パージ前に backup / ログ収集基盤へ複製された行；監査行が応答の到達を意味すること（書込は応答前）；`allow_anon_tokens` 時の `user_id`（呼び出し元申告の `sub`）の真正性・形式；設定で 90 日超にした保持；`:connection_audit_purge_ms` を 0 以下にしたときのパージ；SQLite writer 競合時の可用性（`/tokens` は fail-closed で 503） |
| world 音声通報受付・送信者帰属検証・隔離保存 | 通報に添えた音声の改ざん／他人の鍵での詐称（対象者へのなりすまし通報）；巨大・多量の本文や署名検証で Port・CPU を飽和；部分失敗で「受付済み」と返す；隔離クリップへの無統制アクセス・公開バケット流出 | `POST /api/v1/moderation/voice_reports`: auth JWT + `voice_report` 専用 RL（IP+user・短長窓）→ **その後に**本文を実受信バイト数／総読取時間で有界に読む（`VoiceReportBody`；汎用 `Plug.Parsers` / PoP raw-body へ渡さない）→ 専用の有界 Rust Port（`voice-report-intake`・Manifest Port と分離）が Protobuf 解析・BLAKE3・`seq` 重複拒否・デコード前後上限 → **OTP が接続メタデータ監査ログの発行行と照合**（同室・同 `room_key_epoch`・有効期間の重なり・`(sender_sub, session_pub, epoch)` 一致・`timestamp_ms` を有効期間 ±120 s に束縛し、さらに両者が**同 epoch で重なった区間**にも束縛＝過去の別 epoch の同席で別 epoch の音声を通さない）し Ed25519 を検証（`VerifySlots` で同時数上限）。署名不正・詐称・改ざん・60 s 超・全数揃った区間のダイジェスト矛盾は**拒否して何も保存しない**。欠番あり／チェックポイントなしは受理するが `verified` と扱わない。保存は `pending` 行 → **PUT 前に `put_pending` 墓標** → 隔離ストア PUT → `accepted`（墓標は受理成功で消去；部分失敗は受付済みと返さず・同一 `request_id`＋同一内容の再試行で再開；開いている所有行があるキーの墓標は sweep スキップ）。隔離ストアは公開 assets CAS と別系統（prod は private R2・https 必須・未設定は fail-closed）。クリップは HTTP で読めず、運営内部経路（`mix` タスク／release rpc）のみ・**取得のたびにアクセス監査行を先に記録**（失敗なら返さない）。保持は既定 180 日／クローズで **クリップ→行**の順に削除 | 実際の同席・聴取・発話者／発話時刻の証明；**E2EE ではない**（検証サービスが添付を読める。運営から復号不能とは称さない）；R2 バケットの非公開・保存時暗号化・最小権限（運用確認事項・`WORLD_VOICE_REPORT_R2_ENCRYPTION_ACK` は宣言であり world は検証できない）；`--operator` は自己申告（審査責任者の任命・取得権限と R2 読取資格の分離・アクセス監査の定期レビュー・削除確認は運用手順）；アクセス監査行の purge（保持のみ）；Proprietary 隔離ヒューリスティック（OSS に置かない）；審査結果の利用者通知 |
| client 音声受信門番・Fast Discard | 他人の鍵で署名した音声をミュート済み相手の `…/audio/{sub}` に載せてミュートを回避する；偽造・replay・巨大 payload・大量 put による CPU / メモリ消費；Leave / 鍵回転後に旧音声が再生される；ミュート→即解除でキュー済み音声が復活する | 受信順は **キー式形状・自エコー → Fast Discard**（ミュート / ブロック / Safe Mode 非フレンド / 範囲外は AEAD・decode・DSP・report ring より前に破棄）→ Presence 既知 sub・room / per-peer / stranger トークンバケット → `AeadKind::Audio` の live 鍵のみで open（dual-open なし）→ decode limits（借用ビュー）→ **キー式セグメント sub の Presence `session_pub` で Ed25519 検証**（他人の鍵・他 sub の鍵での署名は不一致で破棄）→ 64 要素 replay window（署名検証後にのみ更新）＋退役タイムストーン → 再度 audibility 確認 → Opus decode → jitter → report ring。per-peer 状態は署名検証後にのみ生成（最大 64）。mute / block は `VoiceControl` が flush epoch を刻み、最終ミックスでも毎 tick 再確認する（解除後も mute 前のキュー音声は復活しない）。受信キューは `RingChannel`（drop-oldest）。送信は mic 既定ミュート・transmit gate 承認後のみで、DTX 無音は送らない。指紋（armed / bus generation / host generation / live Room 鍵 epoch / `session_pub`）変化・Leave で RX ストリーム・TX 状態を全リセットし（Manifest と Presence の host generation が一致するまで arm しない）、Leave は音声スレッドを停止して report ring を解放する。report ring への書き込みは ring ロック下で lifecycle・指紋・audibility を再確認する。flush / 世代切替時はアプリ内の混合済み再生キューも無音化する（OS へ引き渡し済みは取り消せない） | ライブ音声の計算正当性・送信者の world 認証（host 署名 Presence を信頼）；ネットワーク遅延・欠落（`CongestionControl::Drop`・再送なし；口→耳・公開人数上限は [§6.4](../../roadmap/Protection_of_Minors_in_Calling_Services.md#64-公開音声の判定条件)）；他人のキー式セグメントを使った偽造 flood に対する per-peer 予算保護（room 予算で CPU は有界）；ミュートの永続化（ブロックのみローカル永続）；ステレオ定位；OS のマイク許可 |
| client 当事者音声通報 UI・WAN 音声 E2E | 確定前アップロード；切断時の直 P2P フォールバック；旧鍵音声の継続再生；規約すり抜け入室；ミュートすり抜け；合成負荷を公開 SLA と誤認 | Desktop / VR で対象・理由を選び 2 段階確認後のみ `POST …/voice_reports`（確定前ゼロ・`request_id` 冪等）。ミュート／ブロックは確認なし。退出後はメタデータから音声なし／明示保持時のみ RAM 下書き ≤5 分。Hermetic Compose で AEAD+Ed25519 中継・なりすまし `BadSig`・minor `allow_p2p==false`＋監査・通報 201／偽造拒否・ミュートすり抜け破棄・Relay 切断でマイク再開なし／`peers_zid` 空・鍵 rotate で旧 AEAD 破棄・ToS bump で 409/403/空通報 201 を検証。負荷は記録専用（[Phase 2c](../../roadmap/slices/x0154-client-voice-report-ui-and-wan-e2e.md#phase-2c)） | 実マイク・実 HMD・口→耳；合成値＝公開人数上限；Frame 併走の空間同期影響（未計測）；Presence 本番鍵配送の完全性（probe は Token `session_pub` を自前投入）；ダイレクト P2P；[§6.4](../../roadmap/Protection_of_Minors_in_Calling_Services.md#64-公開音声の判定条件) 公開判定一式；審査通知・ディスク保存・第三者一括添付 |
| client フレンド判定・パーソナルスペース・Voice UX | 近づいた非フレンドの声／アバターを減衰させない（フレンド偽装・古い答えの延命・Leave 後の取得結果の混入・未成年がシールドを切る）；閲覧者が第三者の関係を覗く；フォーカス喪失後も Hold PTT が送信を続ける；デバイス切替後に旧 gate のまま送る；マイクテスト音声がネットに出る；パニック時に非フレンドの声／姿が残る；再起動後にブロックが消える | auth `POST /api/v1/social/friends/check` は**認証済み閲覧者本人**と対象 id の関係のみ（一括 ≤ 64・422／非 UUID 等は非フレンド）。`FriendCache` は **fail-closed**（未取得・TTL 90 s・エラー・入室前＝非フレンド）。世代トークンで Leave／サインアウト後の遅延結果を破棄。`peer_shield` が声ゲインとアバター不透明度の両方。tier は JWT 申告（欠落＝Minor＝シールド OFF 不可）。距離不明／非有限は 0 m（fail-closed）。`SelfMicState` は voice スレッドが gate／デバイスから publish（Unavailable 時は送信中にしない）；Hold PTT はフォーカス喪失・ownership／デバイス切替・Leave／RelayLost で解除＋ mute；マイクテストは audio-io 契約どおりエンコード前に抑止；参加者別音量は最終ミックスへ。話者フラグは受信 RMS＋ hangover（表示のみ）。Safe Mode は非フレンドを overlay で無音＋非表示にし自マイク OFF（個別 bits は汚さない；解除後も mic OFF・個別ブロック維持；Leave では維持・sign-out で解除）。操作は chrome Hearing / Room → Voice / Desktop `F6` / XR 両手 context 和音（Dash 閉）。ローカル永続ブロックはアカウント単位の `voice_blocks.json`（Win `%APPDATA%/Alchemy/`・Unix `~/.config/alchemy/`、peer `sub` のみ）→ **sign-in** で当該アカウント分を `Blocked` 再適用（sign-out は RAM のみクリア） | Presence 未到達の相手のアバター単位の保証；関係変更の即時反映（最大 TTL）；フレンド照会の専用レートバケット未導入；DB 障害＝空配列（安全側）；申告 `age_tier` の真偽；サーバー側ブロック同期・端末間共有；Mute / devices / TalkMode / Safe Mode の永続化；CustomUIX ネームプレート／Desktop コンポーネント HUD；公開時の未成年「相互フレンド限定」送信（クローズドαでは保証しない）；Safe Mode 中の自動退出 |
| auth `relation_outbox` | social revoke 後も旧鍵で social 可視 Room を復号し続ける | 全 `unfollow` / `unfriend` 成功が同一 TX で `relation_outbox` を残し、2hop `affected_owner_subs` を載せて world `relation_changed` へ **2xx まで再送**（claim + SKIP LOCKED）。world は rotate **成功後**に `event_id` を record（冪等）。周期 `:drain` は `timer_ref` **1 本**；social 後の `kick/0` は `:kick` で即時 drain しポーリング連鎖を増やさない。loopback に pending / oldest age / max attempts | 既発行 Room Token JWT の即時失効（TTL；**新 epoch 平文は旧鍵で読めない**）；影響集合の厳密最小性（過回転可）；record **前**の並行配送による過回転；クロスノードの単一タイマー；`delivered` の無期限保管（既定 7 日 purge）；push ヒント無しの Token 再取得以外の即時配信 |

## ホスト端末プロセス境界

| 経路 | 脅威 | 防御 |
|:---|:---|:---|
| Zenoh `host_control` | WAN peer が shutdown を送る | 既定購読しない（`ALCHEMY_HOST_CONTROL` opt-in） |
| client `HostSupervisor` → host | ローカルのみ graceful stop；UI host の access JWT 失効 | TCP `127.0.0.1` + ワンタイムトークン + **AUTH_PUSH** で親が短命 access JWT を再供給（`refresh_token` は子に渡さない；IPC `OK`＝inbox 受理、適用は ParentBroker のみ；親は durable 子へ push しない）。親 remember-me refresh は OS vault（prefs は key id のみ；不能時 session-only） |
| client Exit → host | ホスト中に部屋を落とす | **終了前 Handover stub**（失敗→部屋終了）。異常終了は Job Object / PDEATHSIG 道連れ + world 死活で別ホスト昇格。Exit Client only（host 維持）は**廃止** |
| `GET /metrics`（host/client/assets） | 公網・Tunnel 経由の運用スクレイプ | **専用 loopback bind**（`ALCHEMY_METRICS_ADDR` / `ASSETS_METRICS_ADDR`）。公開 API ポートに載せない（Tunnel→127.0.0.1 で peer が loopback に見える経路を避ける） |
| 任意起動 `ai-server`（Optional Profile・s-999 / s-1002） | 標準構成への AI 混入・巨大／壊れたフレームによるメモリ枯渇・同時実行によるキュー詰まり・障害後の二重応答／子残留・ログへの識別子漏洩 | 標準構成（`auth`/`world`/`assets`/`client`/`relay`）から完全分離（未起動・未接続・依存なし）。親子専用 stdin/stdout のみ（公開ポート・分散 Erlang なし、stdout はフレーム専用・診断ログは stderr 固定）。4 バイト長さヘッダで確保前に `1..=16_384` B（16 KiB）を検査し、0・上限超過・途中 EOF は境界復元不能として接続クローズ＋子ワーカー回収。`version=1`・`kind∈{explain,propose_box_row,cancel}`・許可フィールドのみ受理（未知版／操作／フィールドは拒否）。同時実行 1 件・待ち行列なし（処理中の追加 `explain`/`propose_box_row` は `busy` 拒否、`cancel` は処理中も受付）。`restart: :temporary`＋`Task.Supervisor` で自動再送なし・取消／期限超過／異常終了／親 EOF で確実にワーカー回収し二重応答を防止。ログは結果区分・所要時間・件数のみで要求本文・応答本文・`request_id` を出力しない。**非保証**: 実モデル推論品質、対話永続化、クライアント UI、実ルーム接続、ワールド編集権限（Mock を実モデルとして公開しない） |
| client 任意 AI 選択確認・同意ゲート・読み取り専用説明・配置案プレビューと明示承認反映（Optional Profile・s-998 / s-1001 / s-1002） | 標準配布への AI 混入；未同意・未入室・庭・共有ルーム・他者／由来不明オブジェクトからの誤送信；確認内容と送信内容の食い違い；親子の名称／他 Slot／運営・会員・ルーム ID／資格情報／会話・音声／アセット URI・配置座標の漏洩；選択 A→B→A・対象変更・撤回再同意・再入室・運営/会員切替後の遅着応答誤表示；不明な候補 ID・観察と矛盾する候補・自由文や操作命令による編集誘導／誤表示；説明応答の配置案誤転用・未承認での共有シーン汚染・基準点／権限／世代変更後の古い案適用・二重承認による重複生成・ホスト拒否時の部分残存・応答不明時の重複自動再送；オフ後の送信継続・子プロセス残留・停止失敗による UI／手動編集停止 | 標準配布（`default = []`）から `#[cfg(feature = "ai-experimental")]` で専用 UI・子プロセス管理・フレーミングを完全除外。検証用配布でも既定オフ（`UserAiConsent::NotGranted`）とし、起動直後・錬成の庭・未入室・本人同意前の起動・送信をゼロに固定。運営・ワールド所有者・利用者本人の三者許可と専用試験ルーム（本人以外の入室不可・人数非根拠）・自作試験箱由来（オブジェクト名／モデル指示非根拠）をすべて fail-closed 検証。**説明（`explain`）:** Client 物理投影と同一判定で最小列挙のみ凍結送信し、許可候補 ID・静的許可文言・観察整合を fail-closed 検証、完全読み取り専用に固定。**配置案（`propose_box_row`・s-1002）:** 提案（AI が返す定型仕様：`box`/`red`/`3`/有限間隔 `0.60..=2.50 m` のみ・未知項目や任意 ID/URI/コード/編集 Op・説明応答混入は即拒否、基準点やルーム情報は送信せず手元保持）と確定（本人明示承認後に通常署名・編集権限・保護ロック・素材検証を経て `host-server` `apply_spawn_prefab` が受理し `EditCommit` で確定）を厳格分離。検証済みの同一 `ValidatedBoxRowPlan` をローカル専用 3D プレビュー（共有シーン／当たり判定／Undo／Save 不変・編集要求ゼロ）と承認後の単一 `EditSpawnPrefab` で共用し、再生成・基準点変更・連携停止・退出・入室世代／対象版／権限変更で古い案を無効化、二重クリック時は原子的消費で 2 件発行を防止。拒否時は部分残存ゼロ、応答不明時は自動再送せず確定結果同期後に案内する。オフ（撤回）および各境界で次の送信を止め、`cancel` 送信＋バックグラウンド回収を非ブロッキング実行し、実モデル停止時も手動編集を阻害しない。**非保証**: 共有ルームの同意集約、自由入力、音声、AI による直接編集、任意コード／Formula／外部素材生成、既存オブジェクトの変更／削除、送信済み操作の自動取消、複数提案の一括 Undo、自動保存、送信済み情報の撤回による未送信化 |
| 任意起動 `ai-server` → `ai-inference`（Optional Profile・s-1000 / s-1001） | BEAM 内 NIF 経由のクラッシュ・強制中断不能・メモリ空間共有；未承認／破損／コード混入モデルの読込；推論プロセスからの外部通信・任意ファイル読取・子プロセス起動；親資格情報の環境変数漏洩；モデル応答への自由文・操作命令混入；異常終了・上限超過時の自動フォールバックや子残留 | 実推論は NIF を採用せず、`AiServer.Backend.RustPort`（Elixir `Port`・明示設定時のみ起動・自動探索禁止）で独立バイナリ `ai-inference`（Linux x86_64・Pure Rust `candle` 0.11.1 CPU 専用・Python/C/C++ 依存なし・MPL-2.0）へ隔離。親の環境変数をクリアして `RAYON_NUM_THREADS` のみ渡し、応答の許可キー・`mock==false`・`model_id`・許可 `candidate_id`・静的許可文言外の自由文／操作命令を fail-closed 検証（`:invalid_backend_response` で拒否）、取消／期限超過／終了時は OS プロセスを含め回収する。`ai-inference` はモデル読込前に `PR_SET_PDEATHSIG(SIGKILL)`・`setrlimit`（ハードリミットクランプ）・`PR_SET_NO_NEW_PRIVS`・Landlock LSM（許可モデルファイル 1 件のみ `READ_FILE`）・seccomp-bpf（`socket`/`connect`/`io_uring_*`/`execve`/`fork`/`bpf`/`ptrace` 等を `EPERM` 遮断）を不可逆適用し、シンボリックリンク・サイズ上限超過・SHA-256 不一致・非 `llama`・実行コード要求メタデータキー・入出力トークン上限超過を拒否。過負荷・期限超過・取消・推論不可・形式不正を区別し自動再送／Mock 切替を行わず次の明示要求で復帰可能。**非保証**: Windows/macOS・GPU 対応、自由対話の品質、OS カーネル脆弱性下での絶対的隔離、ワールド接続・編集権限 |

## 参照スライス

| ID | 境界まわり |
|:---|:---|
| x001e | Tunnel prod / host_control off / seed / assets CI |
| x0021 | Token refresh / clamp / host role |
| x0022 | liveliness jti / WAN TLS |
| x0023–x0026 | session / Frame 検証 / snapshot / attestation / seal |
| x002d / x004f / x006b / x006c | assets Quota 原子更新 / BlobGrant 台帳 / PlaceRead |
| x0030 | shared-sim（分類の単一正本；信頼境界の変更なし） |
| x0031 | Trust boundary 正本初版（脅威モデル / 防御責任） |
| x0032 | localhost IPC（旧 launcher；現行は client HostSupervisor） |
| x0034–x0036 | world visibility ACL・owner 権限系 |
| x0038 | Manifest / Presence 検証失敗は discard（leave しない） |
| x0039 | canonical ManifestSeal（署名 oracle 廃止） |
| x003a | `(host_generation, revision)` 単調ゲート（replay 拒否） |
| x003b | decode byte/count 上限 + prod S2S env + world test DB 隔離 |
| x003e | Room Token `cnf.spk` == `session_pub` 束縛 |
| x0040 / x009c | host Intent rate limit（soft-global + per-`session_pub`）・JWKS hard stale |
| x0041 | Grab hold aim / offset 距離クランプ（開始と同一定数・実体 ≤~2·MAX） |
| x0043 | auth `/internal/*` ingress 404 + Social rate limit |
| x0044 | client world_jwks soft/hard + unknown-kid cooldown |
| x0045 | host Room Token alg/iss/aud/exp/room 否定系テスト |
| x0049 | localhost metrics（公網・Tunnel に出さない） |
| x004e | Relay Agent Allocation → mTLS（互換）；role ACL；`wire_cap` キー式（ルーティング） |
| x0066 | world が CSR から短命 mTLS を署名；zenohd は同一 client CA で検証；IP allowlist 非保証 |
| x0067 | zenohd role CN キー族 × 非対称 put + `declare_subscriber` egress ACL |
| x0069 | Room 鍵 AEAD（XChaCha20Poly1305）；部屋機密性の第2壁；`wire_cap` 秘匿は非保証 |
| x0070 | headless trust consumer + WAN 否定系 E2E（偽 seal で watermark 不変；wildcard でも他室平文不可） |
| x0081 / x0084 / x00d4 | world host-token `cnf.spk` PoP・操作別 IP+`room_id\|jti` RL・PoP nonce 一回限り ETS |
| x0087 | 実 host WAN 一往復（CSR→credential worker→sealed Frame Accept） |
| x0088 | Relay Agent allocate: 検証済み sub + peer IP 短長窓 throughput（429 + Retry-After；openssl 前） |
| x009d / x009e | canonical scene writer（`owner ∪ editor_subs`）・`session_overlay`・takeover（`owner ∪ eligible_host_subs`） |
| x009f / x00cf | 親 client 資格情報 broker（AUTH_PUSH / ParentBroker）・remember-me OS vault |
| x00b0 | `…/sim_state` queryable（計画 handover；guest ACL deny） |
| x00b2 / x00b3 | `…/edit` 提案＋確定レーン（Dual-auth / control_seq / tip 非巻戻し）・live ops bridge |
| x00b5 | SpawnTicket（assets 発行・world `(jti,blake3)` 1 回消費） |
| x00b7 | overlay→canonical Save（edit Save の world HTTP 門番） |
| x00be / x00c0–x00c7 | `…/frame/cell/*`・`…/frame/lod/*` WAN ACL 明示と Moore per-key / LodCell 購読 |
| x00cc | assets VCS push（owner-only・Port 検証・件数上限） |
| x00d7 | social revoke → durable `relation_outbox` + world `event_id` 冪等 |
| x00d9 | assets HTTP RL（blob_put / vcs / spawn_ticket）+ VCS PushGate |
| x0105 | kick 拒否リスト（deny+rotate 1 CAS・Token/takeover ゲート；#405 host probe/IPC eviction） |
| x0108 | 新ワイヤ E2E（guest cell put 不達・guest `sim_state` 非受信・SpawnTicket 二重 claim） |
| x010a | trust-boundary に edit / sim_state / SpawnTicket / VCS 行＋スライス完了条件常設 |
| x010e | kick × active-host 原子 revoke（lease/claim/overlay 同 CAS・renew deny） |
| x010f | auth 資格情報 HTTP + world `room_token` / `room_catalog` 短長窓（429 + `retry-after`；#363） |
| x0111 | Dispatcher タイマー 1 本化 + relation_outbox 滞留メトリクス |
| x0115 | trust-boundary に kick / `denied_subs` / relation_outbox 行 |
| x0145–x0147 | auth `age_tier`・world 3 段階レーティング門番（minor × 成人レーティング 403・昇格 promote-only） |
| x0148 | client 未成年ゾーニング UI（minor はカタログ／作成 UI から成人帯を出さない・UI は門番ではない） |
| x0149 / x014d | 音声 Room AEAD（`AeadKind::Audio`）・送信者 Ed25519 署名・WAN `…/audio/*` ACL・Presence `session_pub` |
| x014a | auth JWT `tos_version`・再同意 API（提示版束縛・409）・world `tos_reconsent_required` 入室ゲート・client 最小再同意 UI |
| x014b | world 音声経路門番（`World.VoiceRouting.allow_p2p/1` 定数 `false`・`/tokens` 応答に `allow_p2p: false`） |
| x014c | world 接続メタデータ監査ログ（`connection_audit_logs`・失敗時は資格情報を返さない・90 日 `ConnectionLogPurger`） |
| x0151 | client 音声バス（`…/audio/*` drop-oldest 購読＋20ms 音声スレッド・Fast Discard・Presence `session_pub` 検証ゲート） |
| x0152 | client パーソナルスペース結合・Voice UI（`FriendCache`・`peer_shield`・PTT・Safe Mode・ローカル永続ブロック） |
| x0153 | world 音声通報受付（帰属検証・隔離保存・空ボディ可） |
| x0154 | client 当事者通報 UI・Hermetic WAN E2E（5+3 シナリオ）・Compose 負荷記録・正本整合 |
| x0155–x0169 / s-692 | Web Guest / WebTransport Gateway 一式（WT ticket・1-RTT 認証・案 A′ allocate・Narrow Join・T1/revoke/lease・本番 bin・Compose・S0 静的入口・Wasm 検証。詳細は [wt-gateway.md](wt-gateway.md)） |
| s-814 | `StaticMesh` `alch://` URI 構文検証・既出／チケット確認済み `blake3` 出所照合・client 未知外部 authority fail-closed |
| s-888 | Context Radial 共有 SceneStore 化（`ContextRadialRoot` 配下の操作 Op を `Privileged` 含め本人限定・`Despawn` のみ `Privileged` 例外許可） |
| s-897 / s-899 | 30Hz `FrameDelta`（`…/frame*`；host `NET_HZ=30`・物理 `PHYSICS_HZ=60`）の FlatBuffers 切替（外側 64B Ed25519＋8B `"ALCHFD01"` ドメイン分離＋`root_with_opts` Verifier；`…/snapshot` は Protobuf `RenderFrame` 維持） |
| s-940 | Formula / Dual-AST Ring 1 書込の編集 ACL 統合（`FormulaRoot` / `Logic` 最終書込アクター記録＋未記録時は有効区画所有者へ fail-closed フォールバック） |
| s-942 | WAN zenohd ACL への `…/edit_log` 最小権限追加と WAN E2E 増分 catchup 検証固定 |
| s-963 | `auth-server` 運営設定（`OPERATOR_*`）の起動時 fail-fast 検証と認証済み `GET /api/v1/auth/me` への自己申告 `operator` 付与（未設定時は省略・`jwt_issuer` 不変） |
| s-965 | client 端末永続状態（`OnboardingPrefs`/`ConnectionProfile`/`RefreshVault`/`voice_blocks.json`）の `(auth_url, operator_id)` 境界分離と `/me` `operator_id` 不一致時の事後検知・自動再送停止 |
| s-966 | `auth-server` / `world-server` / `assets-server` の認証不要・IP レート制限付き `GET /api/v1/operator`（4 項目限定・未設定時 404）と client 資格送信前照合ゲート（`api/operator/`・Auth/World 一致＋保存値一致＋`schema_version==1`・リダイレクト拒否・不一致/未確認/障害 3 区分・障害時の資格保持） |
| s-974 | client 対話起動 Remember Me 復元の非同期化（`api/operator/async_restore/`・`session_flow/boot_restore/`；読み取り専用ワーカー評価と `(generation, auth_url, world_url, auth_work_epoch)`＋終了フラグ照合により、手動入力・接続変更・ログアウト・終了後の遅着 UI 遷移および認証状態・Vault・設定副作用をすべて拒否） |
| s-990 | client 端末の前回入室参照（`onboarding.json` `last_rooms`、`prefs/operator/resume.rs`・`session_flow/resume.rs`）を `v1:blake3(operator_id \0 user_id)`＋`world_url` 境界へ分離し、入室成立時のみ非機密最小参照を保存、再訪時は確認済み所属かつ現在カタログ照合成功時のみ Home/MainHub へ「前回の続きを楽しむ」を表示して明示 Join のみ許可（自動 Join 禁止・認証情報／Room Token 非保存） |
| s-999 | 任意起動 `ai-server`（Optional Profile・Elixir/OTP 独立アプリ・外部依存なし・MPL-2.0・`AiServer.Backend.Mock`）。標準構成非侵入、親子専用 stdin/stdout 4B 長さ付き UTF-8 JSON（≤16 KiB 確保前検査・境界復元不能時クローズ）、`explain`/`cancel` 限定・未知項目拒否、同時 1 件・待ち行列なし、取消／期限超過／異常終了／親 EOF での二重応答・自動再送・子残留防止、stderr 固定ログでの識別子非記録 |
| s-998 | client 任意 AI 選択確認・同意ゲート（`ai-experimental` feature 分離・既定オフ・三者許可・専用試験ルーム・自作試験箱由来・単一凍結スナップショット送信・5 世代遅着破棄・非ブロッキング取消＆子プロセス回収） |
| s-1000 | 独立 Rust CPU 推論バイナリ `ai-inference`（Optional Profile・Linux x86_64・Pure Rust `candle` 0.11.1 CPU 専用・Python/C/C++ 依存なし・MPL-2.0）と `AiServer.Backend.RustPort`（Elixir Port・NIF 不採用・親環境変数サニタイズ・自動フォールバック禁止）。モデル読込前に `setrlimit`・`PR_SET_NO_NEW_PRIVS`・Landlock（許可モデルファイル 1 件のみ読取）・seccomp-bpf（ネットワーク/`execve`/`fork` 遮断）を不可逆適用し、SHA-256・サイズ上限・GGUF メタデータ（実行コード要求キー拒否・`llama` 限定）・入出力トークン上限を検査して許可候補識別子のみ返却。異常終了・形式不正・上限超過・期限超過・取消を区別し、次の明示要求で復帰可能（Windows/macOS・GPU・自由対話品質・カーネル脆弱性下での絶対的隔離は非保証） |
| s-1001 | 選択した箱の読み取り専用実モデル相談（Optional Profile：`client --features ai-experimental` ↔ `ai-server --backend rust_port` ↔ `ai-inference`）。Client 物理投影（`entity_enclosing_rigid_body` / `entity_object_root_collider_view`）と同一判定で観察し、クライアント側および `RustPort` 側の双方で許可候補 ID・静的許可文言外の自由文／操作命令・観察と矛盾する候補を fail-closed 拒否。ローカル観察事実とモデル選択説明を分離し、推論不可と観察不足による判断保留を区別。回答表示・拒否・取消・期限切れのいずれも読み取り専用（`EditProposal`/シーン変更/Undo/保存ゼロ）で、実モデル停止時も手動編集を継続可能 |
| s-1002 | 赤い箱 3 個の配置プレビューと明示承認反映（Optional Profile：`propose_box_row` 別操作種別）。提案（AI が返す `box`/`red`/`3`/有限間隔 `0.60..=2.50 m` のみ・未知項目や任意 ID/URI/コード/編集 Op・説明応答混入は fail-closed 拒否、基準点やルーム情報は非送信）と確定（本人明示承認後の単一 `EditSpawnPrefab` → `host-server` `apply_spawn_prefab` 通常署名・権限・保護ロック・素材検証 → `EditCommit`）を分離。検証済みの同一 `ValidatedBoxRowPlan` をローカル専用 3D プレビューと承認後提案で共用し、再生成・基準点／世代／権限変更で古い案を無効化、二重クリック時は原子的消費で 2 件発行を防止、拒否時無残存・応答不明時は非自動再送で同期後案内 |
