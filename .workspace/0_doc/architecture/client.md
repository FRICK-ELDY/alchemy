# client

> **正本**: [`client/`](../../../client/)（Cargo workspace）  
> **ステータス**: x0027（Manifest 駆動）+ x0026 seal + x0025 attestation + x0024 gap→snapshot  
 
> **配送契約**: [`protocol/peer-delivery.md`](../../../protocol/peer-delivery.md)

## レイアウト

| パス | 役割 |
|:---|:---|
| `client/Cargo.toml` | workspace 根（将来 submodule の根） |
| `client/app` | 画面プロセス（パッケージ名 `client`） |
| `client/client-core` | プラットフォーム非依存の編集・マテリアル等（`alchemy-client-core`・S21/S27） |
| `client/voice-bus` | 本番音声ゲート・送受信・ミックス（`alchemy-voice-bus`・x0151；GUI と `voice-e2e-probe` が共有） |
| `client/voice-e2e-probe` | Hermetic WAN／負荷プローブ（x0154・合成フレーム） |
| `client/app/src/system_ui/` | 個人 DashRoot + 公式 Facet（OpenXR / Room を知らない）。`UiAction` を出すだけ（x00d0） |
| `client/app/src/surface/` | boot: Desktop (winit) / OpenXR。デバイス差の吸収 |
| `client/app/src/surface/desktop/` | Desktop 実行器（x00d0）: `session_flow` / `inventory_flow` / `hotswitch_flow` + `job` + 葉 `support`；`mod.rs` は winit・入力・薄い `UiAction` ディスパッチ |
| `client/app/assets/icons/` | Material Icons（静的同梱） |
| `client/host-server` | オンデマンド子プロセスの計算ホスト（XPBD + user_root loco） |
| `client/vcs-store` | Spatial VCS ローカル CAS + negotiate/push クライアント（x00cd；Drive Git 詳細パネル / VCS Save UI は後続。x00ce Context→Drive は別経路） |
| `client/app/src/host_supervisor.rs` | 親 client からの spawn / ready / IPC shutdown / Job Object |
| `client/fixtures/` | Coin_PolygonalMind GLB（CC0） |
| `../protocol` | 共有ワイヤ契約（workspace 外） |

## 保証すること / しないこと

| 保証する | 保証しない |
|:---|:---|
| Zenoh: Manifest / Presence / frame Subscribe、snapshot get、input Publish（`ROOM_ID`・x0017 / x0023） | リレー機能（他人の通信の中継は禁止）・テナント名前空間 |
| MainHub / Leave は **空シェル**（床・世界 mesh なし；x007d）。Join/Host 後の受理 Manifest **distinct** mesh blake3 → assets GET（Bearer/PlaceRead・x001d/x0048）→ `try_apply_world_remount` upsert（`remount_generation` + `wire_cap` + remounted **set** / status と pending 同ロック）→ `SceneGpu::apply_world_mesh_state`（blake3→GPU キャッシュ；#354 multi-GLB）。GET 失敗は **その blake3 だけ** placeholder + sticky（同一 blake3 のセッション内再試行なし・Leave / re-Join で回復；他 blake3 は維持）。描画は entity の blake3 でキャッシュを引き、**動的 draw uniform プール**（初期 64・実効上限 `min(max_buffer_size/stride, MAX_DRAW_UNIFORM_CAPACITY=65536)`；alignment は stride 計算のみ；S23 で旧 16 スロット上限を撤去）。`MESH_DRAW_SLOTS`(=64) は **GLB ダウンロード用チャネル余裕**であり描画天井ではない。host-generation は remounted 集合クリア＋ in-flight discard（GPU flash なし） | 実効上限超の描画；LOD / KTX2 / マテリアル本格 / スキン；細切れ転送の壁時計 30s 上限；mid-GET HTTP abort；失敗 blake3 の自動再試行 |
| GLB decode budget（x0085 / **x00d1**）: 入力 ≤32MiB；展開 = buffers + decoded image +（変換成功時のみ）RGBA ≤128MiB；頂点/index は accessor count を `Vec` 前に検査（≤500k / 1.5M）；画像は **PNG/JPEG ヘッダ寸法を先に** pixel 上限（Σ≤16M）へ掛けてから decodeし、**実デコード寸法がヘッダと不一致なら Err**。RGBA は画像 index ごと 1 変換＋`Arc` 共有。認証 remount は buffers-only。XR は size 問合せ後に入力予算。超過は `Err`（remount→placeholder） | 単一画像 `image` デコード中ピークのゼロ化；WebP/GIF 等の寸法プローブ；GPU テクスチャ dedupe（VRAM）；assets 検疫；ストリーミング mesh |
| Frame: `host_sig` 検証・finite・tick 規則。Manifest は **`world_seal`** + **HostAttestation** + **`(generation, revision)` 単調ゲート**後にのみ `host_pub` 採用；検証失敗は **discard**（入室維持・x0038 / x003a）。world JWKS は soft SWR + **hard stale 300s** + unknown-kid 冷却（受信パス HTTP なし・x0044）。受信 Epoch の補間: host 時刻を既定 1 フレーム遅らせた再生時計（`sim_jitter` / `epoch_mirror`・x00aa。host 時刻の組が揃うまでは壁時計の α にフォールバック）。掴み中の自エンティティは手元予測（Keep / Blend / Snap・x00ab）で即時表示し、`Entity.holder` 権威判定と `acked_intent_seq` 照合で振り回し時の誤拒否および再グラブ直後の旧フレーム誤 Snap を防ぎつつ、他者保持・ホスト解放・未確認グレース超過時は Snap（#558 / #565）。Desktop / XR の通常 Grab 解放時は開始位置から変化した `POS_{X,Y,Z}` を 1 `EditProposal` で Scene Store へ Commit（#565） | **まだ保証しない**: user_root の移動予測（Epoch の目のまま）；`sim_tick`（x00af で proto には載っているが、client の補間時計は net `tick` で代用。`Entity.holder` 不在時のみ距離ヒューリスティックへフォールバック）；クライアント切断時のホスト自動 Grab Commit・投げ静止後 Commit・回転 Commit；欠落デルタ再送 |
| Presence: pin + `host_sig` + Manifest generation 一致 / revision 単調（x0025 / x003a）。失敗は適用しない（discard） | Presence の world 署名；Presence 単独での generation 上昇 |
| 音声バス（[x0151](../../roadmap/slices/x0151-client-zenoh-voice-bus-and-fast-mute.md) / [x0154](../../roadmap/slices/x0154-client-voice-report-ui-and-wan-e2e.md)）: `…/audio/*` を drop-oldest の `RingChannel` で購読し、20ms 音声スレッドが Opus 送受信・最終ミックスを回す。受信は **Fast Discard（ミュート / ブロック / Safe Mode 非フレンド / 範囲外は AEAD より前に破棄）→ 予算 → live 鍵 AEAD → キー式セグメント sub の Presence `session_pub` で署名検証 → replay window → jitter → report ring**。mic は既定ミュート・transmit gate 承認まで送らない（DTX 無音は送らない）。指紋変化（鍵回転・host generation・再接続）と Leave で全状態をリセットし、Leave は音声スレッドを止めて report ring を解放する。音声失敗は room bus を落とさない。**Compose で検証／記録済み（x0154）:** Relay 切断後はマイク mute・`RelayLost` で自動再送なし・`peers_zid` 空（Router のみ）；`room_key` epoch rotate で旧 AEAD は破棄・新 epoch のみ再生；30 人／同時発話 5 の送信→ミキサー投入遅延等は [Phase 2c](../../roadmap/slices/x0154-client-voice-report-ui-and-wan-e2e.md#phase-2c) に記録（記録専用 CI・閾値ゲートなし） | **現行の範囲外**: ライブ音声の計算正当性；送信者の world 認証（host 署名 Presence 信頼）；OS マイク許可；口→耳／実機ミュート停止時間（[§6.4](../../roadmap/Protection_of_Minors_in_Calling_Services.md#64-公開音声の判定条件)）；合成負荷＝公開人数上限；Frame 併走の空間同期影響（未計測）；`Drop` による欠落そのもの；ミュートの永続化（ブロックのみローカル永続）；ステレオ定位（`audio-core` に部品はあるが最終ミックスへ未結線） |
| パーソナルスペース結合・Voice UI（[x0152](../../roadmap/slices/x0152-client-personal-space-and-voice-ui.md)）: `FriendCache`（TTL 90 s・世代トークン）を `friend_refresh` が auth `POST /api/v1/social/friends/check`（≤ 64）で更新し、`peer_shield` を最終ミックスとアバター `opacity` の両方へ適用（ブロックは非表示）。Room → Voice（マイク・出力／参加者別音量・シールド・Safe Mode・ミュート／ブロック・話者表示）と Settings → Voice（TalkMode Toggle/Hold・デバイス選択・マイクテスト）は `SharedState::voice` を Desktop / XR が直接操作し pull 再描画。`SelfMicState` は voice スレッドが gate／デバイスから publish（Dash chrome 追従）。PTT: Desktop `V`（テキスト入力中は無効）／XR 右 `context`（Hold 時）；フォーカス喪失・ownership／デバイス切替・Leave／RelayLost で Hold 解除＋ mute。公式既定ネームプレート（`NameplateProvider`・ワールド空間ビルボード・`sub` 先頭 8 文字＋ talking/muted）を描画。tier 既定は Minor（シールド OFF 不可）。**Phase 3:** Safe Mode（chrome Hearing / `F6` / XR 両手 context / Voice ボタン）は非フレンド無音＋非表示＋自マイク OFF（解除でも mic OFF 強制・個別ブロック維持）。ローカル永続ブロックはアカウント単位の `voice_blocks.json`（sign-in で再適用） | 第三者の関係一覧；Presence 未到達中のブロック非表示；ステレオ定位・距離ロールオフ；Mute / devices / TalkMode / Safe Mode の永続化；サーバー側ブロック同期；Inspector／CustomUIX によるカスタムネームプレート・Desktop コンポーネント HUD（Feel U2 委譲）；公開時の未成年「相互フレンド限定」送信（クローズドαでは絞れない） |
| 音声通報（[x0153](../../roadmap/slices/x0153-world-voice-report-api.md) / [x0154](../../roadmap/slices/x0154-client-voice-report-ui-and-wan-e2e.md) Phase 1–2c）: Voice パネルの `Report...` と Settings の Safety 欄から、対象・理由を選び **2 段階確認** を経て、音声なし、または対象の最大 60 秒（本人音声は別の明示選択・既定 OFF）を添えて非同期に送る。確定前の送信ゼロ（`ReportFlow` が `Confirm`、または再試行可能な `Failed` 以外の送信を拒否）；Confirm で本文と `request_id` を凍結し再試行は同一内容で重複受付しない；退出後は直近の参加者メタデータ（≤ 64・同ログイン内のメモリのみ）から音声なし通報、「通報用に保持して退出」を明示した場合のみ RAM 下書き（≤ 5 分）が残る。クリップは `voice-clip` の RAM リングから切り出し、world の `POST /api/v1/moderation/voice_reports` へ Bearer で送る（トークン・クエリは表示・ログに出さない）。Hermetic Compose: 5 シナリオ（中継・なりすまし破棄・minor `allow_p2p == false`＋監査・通報成功と偽造拒否・ミュートすり抜け破棄）＋ Relay 切断／鍵世代／ToS 版切替（再同意待ちでも空ボディ通報可）＋負荷記録（[Phase 2c](../../roadmap/slices/x0154-client-voice-report-ui-and-wan-e2e.md#phase-2c)）。`voice-e2e-probe` は本番と同じ `voice-bus` を通すが、Presence 経由の本番 `session_pub` 配送は通さず Token の鍵を自前投入する | **現行の範囲外**: 在室・聴取の証明（サーバは発行区間の重なりを見るだけ）；ディスク保存・自動録音延長；同席した第三者全員の一括添付；OS のスワップ・クラッシュダンプなど、OS が作ったバッファの複製の消去（凍結本文のゼロ埋めはベストエフォート）；通報審査結果の通知；送信中にダイアログを閉じた後の失敗表示；実マイク・実 HMD・実 WAN での挙動（E2E は合成／ヘッドレス）；Presence 本番鍵配送の完全性；[§6.4](../../roadmap/Protection_of_Minors_in_Calling_Services.md#64-公開音声の判定条件) 公開判定 |
| Zenoh sample: class 別 **decode byte/count 上限**超過は drop（x003b） | router 側 max payload |
| Manifest entries → mesh blake3 / box=`half_extent` 描画 / Grab=`SCENE_FLAG_GRABBABLE`（x0027）。分類は `alchemy-shared-sim` `ManifestIndex` / `EntityKind`（x0030）。entity 表 upsert/remove。late join / **tick gap** は snapshot 置換（クールダウン 500ms・x0024） | loco の client 解釈・boot 後の mesh blake3 再取得 |
| Desktop: WASD/Space/C → Intent（look yaw 相対）。クリックで Confined（失敗時 Locked）→ マウスルック。look 中 LMB/RMB → Grab（遠距離 10km・ホイールで距離操作・`E`+マウスで回転）。`show_lasers_in_desktop_mode` ON 時は 3D ベジェビーム＋コンテキスト別先端カーソルを描画（Dash 閉時）（x0013 / s-562 / #556） | 感度 UI / クロスヘア必須 / Reversed-Z 深度バッファ（標準 Z `near=0.05..far=10km` のため 1km+ 近接面で Z ファイティングし得る） |
| Presence で自 entity 解決→カメラ；他 root は色付きボックス（x0015 / x009b）。欠落で unset（x0016）。Home タブ login/register/logout（x0018）。logout は Leave + liveliness undeclare（x0019）。`AUTH_USER` / `ALCHEMY_AUTH_TOKEN` はサイレント **login のみ**（部屋は MainHub Participation / Organizing）。`ZENOH_CONNECT` LAN | `USER_ROOT_SLOTS_MAX`(=32) 超・アバター GLB・XR 文字入力 |
| OpenXR: 左右 thumbstick（aim 相対・倒し量・加算）→ Intent | Vive トラックパッド専用 / ホバー |
| OpenXR: `XR_EXT_render_model` 時に実機コントローラ GLB（ルート pose + 埋め込み baseColor + animatable node） | SteamVR パス直読み／PBR（MR/normal 等）／手トラ |
| OpenXR: ダッシュ開→UI レーザー（Dash / Context への Stickiness・トリガー引き始め Press-Lock・吸着点へのベジェしなり・ホバー種別別先端カーソル倍率）；閉→ワールドレーザー＋ Grab hold（片手グリップ専用・立ち上がりエッジ開始・掴み手解放・Index `/squeeze/force`；レーザー先端基準の遠距離 10km 追従・Grab 終点ロック・二次ベジェ曲線描画・掴み手スティック Y で距離／X で yaw 回転）（x0011 / s-554 / #556 / s-560 / s-562） | Steal／Haptics 振動／ダブルクリック判定／コントローラー手首ロールの自動追従／Reversed-Z 深度バッファ（標準 Z `near=0.05..far=10km` のため 1km+ 近接面で Z ファイティングし得る）／Facet 並べ替え／WorldRoot／CompositionLayerQuad／`khr/simple_controller`（`/input/squeeze` 不在）での Grab |
| auth login → Room Token は **bind Intent のみ**（Token 発行時に `session_pub`→`cnf.spk`・x003e）。以降は Ed25519 session（x0023）。host generation 交代は新鍵を pending に置き、Token 到着後に鍵+Token 一括 swap（取得中は旧鍵+旧 Token） | OSC / Dual Editor；debug `ALCHEMY_ROOM_TOKEN` bypass は **cnf 無しだと bind 失敗**（本物 Token を使う） |
| `HostSupervisor`: Join では host 未起動。Start / Worlds Host は `ensure_running_for_room`（`ROOM_ID` 不一致なら再起動）。ready は IPC bind 直後。Windows Job Object / Linux PDEATHSIG（**process-lifetime helper スレッドから fork** — PDEATHSIG は fork した *thread* 終了で発火するため `auth-http` では fork しない；#425。`ALCHEMY_HOST_BIN`）。Exit は Handover stub → IPC SHUTDOWN。Leave/Logout は host 維持。Exit Client only 廃止。**x009f**: UI access JWT 注入時は ParentBroker（`ALCHEMY_AUTH_BROKER` + `EXPIRES_IN`≥1；欠落は **spawn / bootstrap / 同一 room Host** を拒否）。親は **login / register / silent·remember-me 適用 / soft-refresh / Host 起動直後·同一 room** で IPC `AUTH_PUSH`（`auth` lock 解放後に retry；`refresh_token` は子に渡さない）。再ログイン時 push は必須（host 維持前提）。`AUTH_USER` / 親 env 長命 `ALCHEMY_AUTH_TOKEN` は従来どおり自己 refresh（その子へは push しない）。**x00cf**: remember-me refresh 本文は親 OS vault（`onboarding.json` は `refresh_vault_key` のみ；旧平文は migrate 除去；不能時 session-only） | deep link / トレイ / 本実装 Handover / host crash 自動再起動 / `cargo run` 道連れ / launcher discovery；入室維持のままの Host Rescue；親落ち後の子単独 refresh；IPC `OK`＝inbox 受理のみ（非 ParentBroker 適用拒否は消費済み）；vault 不能環境での remember-me 永続；OS vault 強度・同期 |
| host: world `GET …/scene` → XPBD `from_entries` + sealed Manifest 公開（x0027 / x0093）。60Hz + session gate + `is_finite` + Grab 開始距離（x0021）+ **hold aim/offset クランプ**（x0041）+ **Intent rate**（x0040；bind は soft-global 20/10s（成功 JWT 返却）+ per-`session_pub`・map cap・idle=成功消費基準・x0077/x009c；キーは Ed25519 `session_pub`）+ Presence + Leave / jti liveliness / TTL（x0022）+ signed 30Hz 純デルタ + snapshot（`SceneSnapshot` + `op_chain_hash`・S8/S16）。Room Token JWKS は soft SWR + **hard stale 300s**（x0040）。attestation / seal は **credential worker**（x003d）；Frame/Manifest/Presence **`put` は `zenoh-publish`**（x0042・物理は pose ジョブ投入のみ・encode は worker 内 protobuf）。物理は gate + `hard_expire_at` を毎 tick 評価。一時 HTTP 失敗ではプロセスを殺さず、hard expiry 後は配信停止。再開時は `last_sent` から catch-up。**x009f**: ParentBroker 時は親 `AUTH_PUSH` で access JWT を更新し host Room Token を再発行（自己 login/refresh しない）。長命 `ALCHEMY_AUTH_TOKEN` / `AUTH_USER` は従来どおり。Grab on/off は `alchemy-shared-sim` **SlotGraph** と同期（x0056/x0057）；`pass_held` / `place_held`（x005a）；一般 `reparent` + 循環拒否（x0059）；`SlotUndoStack` API（x005b・UI 入口は後続）。**編集レーン（S1〜S28）:** 12 種 `EditOp`＋原子バッチ；Privileged / CoEditor RBAC・`SCENE_FLAG_LOCKED`・`EDIT_SCOPE_OWNER_SUB`・SoftLease（Grab 調停含む・S14）；`EditCommit.op_chain_hash` / `…/edit_log` catchup。**Dual-AST Kernel（S15/S20/S28）:** `alchemy-shared-sim` 実装＋ host `step_dual_ast` 60Hz 結線；Ring1→host 署名 `EditCommit`、Ring2 揮発＝`visual_overrides`（Light/Emissive）＋ transform delta；`PlannedHandoverBundle`（SimState+SceneSnapshot+Dual-AST 状態）で計画交代。**x006d / x0081 / x0098**: Zenoh `…/inventory/spawn` は Room AEAD（`InventorySpawn`）+ session 署名（Token 非搭載）；spawn worker が SessionTable Dual（**`role=host`∧`sub`==計算ホスト** **または** **`sub`==`owner_sub`**；`owner_sub` は scene GET）検証後に **host 自 Token+PoP** で world scene 追記（物理ループ外）；physics は scene+reseal 先→XPBD（拒否時も reseal）。**x007b / x0081 / x0098**: `…/inventory/despawn` も同型 → world DELETE → scene+reseal → mesh remove。owner は guest Token のまま take-out 可；`host_room_token` は非オーナー計算ホストの Intent re-bind 用。**x00d8**: Flat LBVH 構築 O(n)（`(morton, leaf_index)` 添字）；権威 tick（60 Hz / **16.6 ms**）内は **1 rebuild + (substeps−1) refit**；SceneBudget **entries ≤ 4096**（x00a2）を LBVH 計測天井；構築 < 0.2 ms @ 数千は設計目標（`#[ignore]` 計測・CI SLA 非保証）。**x0106 / P1-1**: 既定 EpochXpbd は `clone_columns_from` + publish Arc recycle + XPBD scratch 再利用；容量安定後 **計測対象** Vec（sheet/active_rows/color/overlap/constraint/sub_prev/grab・topo color buffers）backing grow ≤ 0/tick（1k×500・`EpochHotGrowCounter`）；aspirational p95 は同 16.6 ms（`epoch_step_timing_1024_4096` `#[ignore]`；assert 500ms は病理のみ）；`publish_recycle_misses` 累積 | **まだ保証しない（Dual-AST）:** 接触・掴み・視線イベントトリガー；VR 内ノード間ワイヤー可視化；汎用 FieldSpec Read；client 側予測評価。user_root 移動予測 / verifier Spot-Check / 本格 Walk / Steal / floor Manifest 化 / rkyv·bytemuck ワイヤ / 親落ち後の短命 JWT 自己更新 / Intent strike・一時 ban / 未 bind steady の Ed25519 洪水 / bind-pub map 満杯かつ成功消費で全行 hot のときの新規 pub deny / 失敗 JWT 洪水で soft-global 枯渇時の入室遅延 / Prefab 多子 take-out / Frame parent フィールド / Invite ACL；**CoEditor の本番付与**（判定は実装済み・world `editor` role / `co_editor_subs` 配線は未）；本番での期待 `op_chain_hash` 照合と CrashPromote 候補選択（P1-4）；Karras 並列 LBVH；GlobalAlloc / 全ヒープゼロ；LBVH nodes/radix grow；`FrameBridge::tick` レガシー Clone；client ingest deep clone；CI wall-clock SLA / 16.6ms Enforce |
| metrics（x0049）: `ALCHEMY_METRICS_ADDR=127.0.0.1:…` 時のみ専用 localhost `GET /metrics`（tick lateness / late>5ms counter / frame seen+age / JWKS age·hard-stale）。未設定は起動しない | OTLP / 公網スクレイプ / 高 cardinality label（`sub`/`room_id`） |
| ESC（Desktop）/ **A / system Menu**（OpenXR）ダッシュ・下タブ Home/Inventory/**Room**/Settings/Exit（x00b6）・Pinned Exit・Home アカウント殻（x0018）・**Inventory**（**Live のみ**・x007f / **x0098**；Drive blob/prefab take-out→guest+session 署名→host Dual 認可；8/10s ペースの逐次 spawn は UI 外ワーカー；scene 多選択 put-back；Despawn・x007b；XR は選択ペイロード付き Desktop 委譲＋Drive Mirror）・**Room**（入室中のみ・Session/Users/Permissions 枠；Leave/Rejoin/host CTA；Save/Users/Permissions 本体は後続）・Button hover・**単一 Exit**（supervised host のみ Handover stub + IPC；外部/CI host は触らない）。Esc でダッシュ開時は look／Grab 解放。**Context ラジアル**（x00ce；Desktop 中ボタン/T・XR B/Y；Dash と独立；Save ボタンクリック；Grab 保持時「保存」→ Drive put_back；XR は Desktop peer）。編集 ACL の **host 判定**（Privileged / CoEditor・保護ロック・サブツリー ACL）は実装済み（正本は [trust-boundary.md](trust-boundary.md) 編集 op 表） | Facet 並べ替え / Primary・Context **ツール本体**（ラジアル以外）/ サブメニュー階層 / XR 単独 HTTP・Zenoh；host 一括多子 spawn／host spawn ack；put-back+despawn TX；XR 仮想キーボード / 認証付きリモート shutdown；**CoEditor 付与 UI / world 発行 `editor` role**；Room 明示 Save（x00b7 経路）以外の canonical Save；world `editor_subs` Permissions UI |
| Home ログイン後: MainHub（x007c）— **Participation**（公開セッション一覧→Join）/ **Organizing**（Create／Host・Server Operator ゲート）。作成パネルでセッション名 + **アクセスレベル**（=`visibility`）→ Host で create/PUT + 自 host（x0037）。owner 同一アカウント時のみ選択レベルが載る；非 owner は既存 ACL のまま入室し status で区別。ログイン（UI / silent / remember-me）は自動入室しない | UI アート最終化 / テンプレ本実装 / XR Start HTTP / 表示名の永続；Organizing「My worlds」Host 本一覧 |
| Session shell（x007c / x00b6）: カタログ＝見える／Join＝入れる／Live＝読める／Host＝回す。Join と Host 分離（Rescue は owner・実入室のみ）。Waiting / Live / KeyStale / Entering の Leave・host CTA は **Room → Session** サブ；固定 ROOM_ID Join/Start は Settings Advanced。XR KeyStale Rejoin/Leave は PresentationGate → Desktop（x00d5）。PCVR companion の Catalog Refresh／Join／Kick／Takeover／HostRoom は `WorldsPeerRequest`＋`WorldsMirror` → Desktop `session_flow`（x0124；Start／HostRescue は x0123 Gate） | Quest standalone のカタログ HTTP／Join/Host；Host Rescue の入室維持パス |
| Room key epoch / KeyStale（x007e / **x00d2** / **x00d5**）: Token の `room_key_epoch` を AEAD AAD に束縛；≈15s probe は `GET …/room_key_epoch`（Room Token・PoP 不要）で、epoch 不変時（**pending 一致含む**）は `/tokens` を再発行しない。refresh で epoch 前進（**`0→1` のみ pending**；`+2` 以上は KeyStale）→ **pending AEAD stash** + dual-open；新 epoch Manifest seal 成功で `room_key`→`pending` 順に live←pending（pending クリアは live 更新後）・epoch 変化時のみ `bus_generation` bump（Leave なし）。grace（≈300s）失敗は同一 pending ロック内で再確認して KeyStale。XR は `shared.key_stale()` overlay 同期 + Rejoin/Leave を Desktop 委譲 | Zenoh epoch bump ヒント；XR 単独 HTTP Join/Host；grace 失敗時の自動 Rejoin；同 epoch soft-TTL refresh での bus bump |
| visibility 正本は world DB。host `ROOM_VISIBILITY` は **初回 create 既定**；owner の client PUT が後勝ち。Start session は visibility Applied → local host spawn → join（LeftExisting は spawn しない） | 異アカウントが先に create したときの host 昇格 |
| OpenXR ランタイムあり → XR session **+ Desktop companion**（[x0053](../../roadmap/slices/x0053-xr-desktop-hotswitch.md)）。なし／`ALCHEMY_FORCE_DESKTOP` → Desktop のみ。**READY 前は Desktop が Intent 所有**（SteamVR 待ちのデッドゾーンなし）。READY 後 F8 / Settings / presence で切替。`ALCHEMY_HOTSWITCH=0` で auto 初期 OFF。**init 失敗は Desktop Solo 相当継続**。Zenoh 正本は Desktop のみ。XR スレッド panic でも `xr_session_live` をクリア | WSL2 実 HMD；Quest/WebXR 同等 UX；Virtual Desktop presence 完全一致；壊れた近接センサの万能救済（auto 抑止＋F8）；companion 窓の VR 中ミラー描画コスト；Zenoh 無し時の Leave/host shutdown put |
| OpenXR: XR Vulkan を wgpu-hal で採用し SceneGpu dual-eye＋UI／レーザー／コントローラ overlay（x0052 既定）。ash は enable／interop のみ。Desktop 非 active 時は empty layers で session 維持 | multiview；CompositionLayerQuad；Bevy；単一 GPU での窓+swapchain 共有 |

## チャネル分離（C-C + E + x0009 / x004e）

式: `alchemy/dev/room/{ROOM_ID}/{wire_cap}/…`（`wire_cap` は Token 応答のルーティング用・秘匿は非保証。平文の機密性は Room 鍵 AEAD・x0069）。

| キー | 頻度 | 用途 |
|:---|:---|:---|
| `…/{wire_cap}/manifest` | 低（host は 5s 再送で late joiner 補助） | `entity_id → blake3` + `locomotion` |
| `…/{wire_cap}/presence` | 低（割当・解放変更 + 5s 再送） | `sub → user_root entity`（x0015 / 解放 x0016+x0019） |
| `…/{wire_cap}/alive/{sub}/{jti}` | liveliness | client token；host は検証済み jti 一致時のみ reclaim（x0022） |
| `…/{wire_cap}/frame` | 高（動いたものだけ）・**latest デルタ** | 署名付き pose upserts / removes。tick 欠落時は適用せず snapshot（x0023 / x0024）。host dual-publish の tick 正本キー。client **既定は非購読**（x00c5 cell 本線）；`ALCHEMY_ROOM_FRAME=1` 時のみ購読 |
| `…/{wire_cap}/frame/cell/{cx}_{cy}_{cz}` | 高・**latest**（セル別 dirty） | **x00c0 / x00c2**: host が dirty upsert を `CellId` でバケットし非空セルへセル別密封 soft-put（Room は全文・host tick 正本）。**x00c2**: 境界横断・despawn 時は旧セルへセルスコープ removes も soft-put。**x00c3**: 同一 tick 多 cell 合流（`decide_cell_frame_tick` + upsert guard）。**x00c6 / spatial_interest §5**: client 既定本線は Moore 3³ **per-key ≤27**（ヒステリシス差分 resub）；Room frame 非購読；gap / **Interest enter** → Room snapshot；Interest exit prune；自アバターは x00ab prediction（NeedResync は Intent/予測を止めない）。`cell/*` と Moore `|` は本線外。`ALCHEMY_ROOM_FRAME=1` で Room のみ（`ALCHEMY_CELL_FRAME` legacy） |
| `…/{wire_cap}/frame/lod/{lx}_{ly}_{lz}` | 低・**latest**（中距離 sync LOD） | **x00c7 / spatial_interest §6**: `LodCell = floor_div(CellId, 3)`。host は LodCell ごと **occupied user_root 名簿 + exit removes**（空 LodCell は remove-only）を ≤5 Hz soft-put（成功 put 時のみレート更新）。client は LodCell Moore ≤27；**near（cell）優先**；lod removes / lod-Moore 外 user_root prune。epoch は `ingest_applied_world_poses`（**pose のみ・jitter 非接触**；drain 単位で 1 回）。同一 drain は **tick 昇順**のあと **同一 tick LodCell 横断 upsert guard 合流**（x00c3 相当；within-frame upsert∩remove → remove wins）。描画は色ボックスのまま（アバター GLB / スキン非保証）。lod snapshot なし |
| `…/{wire_cap}/snapshot` | queryable | late join / tick 欠落再同期 / **Interest enter 収束**（x00c6）用フル pose（`RenderFrame`・x0023 / x0024）。**P1-1:** host は tip キー `SceneSnapshot` キャッシュ＋ soft レート；Interest enter は `…/edit_log` catchup 先行のうえ pose 用 snapshot |
| `…/{wire_cap}/input` | 入力 | session 署名 Intent（Token は bind / refresh 時のみ・x0023） |
| `…/{wire_cap}/inventory/spawn` | 低 | take-out spawn（Room AEAD + session 署名・x006d / x0081 / x0098 Dual） |
| `…/{wire_cap}/inventory/despawn` | 低 | scene despawn（同型・x007b / x0081 / x0098） |
| `…/{wire_cap}/host_control` | 低（既定オフ） | host 側 opt-in 購読のみ（x001e）。client Exit は `HostSupervisor` localhost IPC（supervised のみ） |

## Desktop バインド（x0009）

| 入力 | 役割 |
|:---|:---|
| Esc | ダッシュ開閉（開いている間は移動 Intent = 0）。Context ラジアル開中はラジアルのみ閉じる |
| F8 | XR companion 時: VR↔Desktop present 切替（x0053。Resonite 相当） |
| WASD | 前/左/後/右（固定 look・yaw=0 相対）※Desktop が入力所有のときのみ |
| Space / C | 上昇 / 下降（Noclip・Fly） |
| T / 中ボタン | Context ラジアル開閉（x00ce）。Y / R は Primary / Secondary キーのみスタブ |
| マウス | ダッシュ開: UI（移動 Intent suppress）。閉: LMB で look capture、移動で yaw/pitch（x0012）；look 中は箱を照準（明るい）＋ LMB/RMB 長押しで Grab（x0013 / s-562；最大 10km）。Grab 中はホイール下（−）で引き寄せ・上（＋）で押し出し、`E` 押下中のマウス移動で視点固定のままオブジェクト回転。ラジアル開中も WASD/look は継続；Save はボタン上で Primary **離す**と発火（Grab の LMB 押しっぱなし対応）；mesh blake3 付きのみ Drive 保存可。Grab 非保持時はリング外へ継続すると閉じる。VR present 中は look/Grab を Desktop 側で出さない |

## OpenXR バインド（x000a / x000b / x000c / x000d / x000e）

| 入力 | 役割 |
|:---|:---|
| A / system Menu | ダッシュ開閉（開いている間は移動 Intent = 0；x00ce で A=Dash にリマップ） |
| B（右）/ Y（左） | Context ラジアル（x00ce）。押した瞬間の空間に固定；反対の手で押すと再配置；ボード外へレーザーが継続して外れると閉じる（Saving 中は維持） |
| trigger + aim | Primary（ダッシュクリック / ラジアル Save クリック）。閉時はワールドレーザー表示のみ（Grab は開始しない；s-560） |
| squeeze（Grip） | ダッシュ閉・ヒット中の押下（立ち上がりエッジ）で該当ハンドの Grab hold 開始（最大 10km）、同ハンドの解放で即解除（Oculus `/squeeze/value`・Index `/squeeze/force`）。Grab 中は掴み手スティック手前（−Y）で引き寄せ・奥（＋Y）で押し出し、右（＋X）で右回転・左（−X）で左回転（掴み手の移動・ターンは抑止；x0011 / s-560 / s-562） |
| 左右 thumbstick Y | その手の aim 相対で前後移動（L+R 加算） |
| 左右 thumbstick X | コンフォートターン（L+R 加算。既定 Snap 30° / Smooth 切替可） |
| Settings タブ | max speed・snap 角・smooth 速度の既定表示。Turn モードはタップで切替 |
| コントローラ見た目 | ランタイム `XR_EXT_render_model` GLB（SteamVR 2.12+）。埋め込み baseColor + animatable node（トリガー／スティック等）。拡張欠如時は非表示のみ |

## アセット

- モデル: Coin_PolygonalMind（Polygonal Mind / medieval-fair、CC0）
- BLAKE3: `fa24848fa7b971718ce6e8dc9bd2d211808fd64e4ddf555feb66d4f82ee1e72a`
- 詳細: [`client/fixtures/README.md`](../../../client/fixtures/README.md)
- Icons: [`client/app/assets/icons/README.md`](../../../client/app/assets/icons/README.md)

環境変数: `ASSETS_URL`（既定 `:4004`）、任意 `ROOM_ID`（既定 `local`・Zenoh キーと Room Token に反映・x0017）、任意 `ZENOH_CONNECT`（既定 `tcp/127.0.0.1:7447`）、任意 `AUTH_USER` / `AUTH_PASSWORD` / `ALCHEMY_AUTH_TOKEN`（設定時は Home UI をスキップしてサイレント **login のみ**・部屋 Join は MainHub・x0018/x007c。**release では seed 既定なし**・x001e）、任意 `ALCHEMY_HOST_BIN`（HostSupervisor 子の実バイナリ。未設定時は隣接 `host-server` または `cargo run`）、任意 `ALCHEMY_FORCE_DESKTOP=1`、任意 `ALCHEMY_HOTSWITCH=0`（x0053 auto 初期 OFF・F8 は有効）、任意 `ALCHEMY_OPENXR_LOADER` / `STEAM_PATH`、任意 `ALCHEMY_ROOM_FRAME=1`（Room `…/frame` のみへオプトアウト；未設定時は x00c6 Moore per-key ≤27 本線・Room frame 非購読・gap/enter→Room snapshot・exit prune；`cell/*` は debug/計測専用）。`ALCHEMY_CELL_FRAME` は legacy（既定決定に使わない；設定時は `ensure_room_bus` が deprecate warn）。host 側のみ任意 `ALCHEMY_HOST_CONTROL=1`（Zenoh shutdown opt-in）・`ALCHEMY_BLOB_BLAKE3`（canonical ManifestSeal と非互換・拒否用途）。  
未設定時は Desktop で Step1/Step2 → login/register → **MainHub**（Participation / Organizing）。自動入室しない。

## 関連

- ワイヤ契約: [protocol.md](protocol.md)
- 転送: [relay-server.md](relay-server.md)
- Room Token: [world-server.md](world-server.md)
- Blob CAS: [assets-server.md](assets-server.md)
- Slice: [x0016](../../roadmap/slices/x0016-presence-slot-reclaim.md) · [x0015](../../roadmap/slices/x0015-presence-slot-assign.md) · [x0014](../../roadmap/slices/x0014-lan-two-client.md) · [x0013](../../roadmap/slices/x0013-desktop-grab.md)
