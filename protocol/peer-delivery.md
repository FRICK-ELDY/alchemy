# Peer delivery（アプリ向け配送契約）

> **Slice:** x0024 · **正本クレート:** [`protocol/`](.)  
> Zenoh は配送部品。本ファイルは **アプリが何を保証し何を保証しないか** の対応表である。

## 語彙

| 語 | 意味 |
|:---|:---|
| **latest** | 古い値は捨ててよい。届いた最新だけが意味を持つ。中間欠落の再送はしない |
| **request/response** | 要求に対する一回の応答（フル状態など）。連続レートは保証しない |
| **best-effort** | 到達も順序も保証しない。受理側の追加ルール（例: `intent_seq`）は別契約 |
| **Blob（参照）** | 大容量はハッシュ参照。バイト本体は Zenoh 外（HTTP CAS 等） |
| **受信成功** | peer / SDK が長さとデコード可能なバイトを受け付けたことまで。アプリ適用・保存完了は含まない |
| **`not-sent`** | 自側が未送出と分かっている失敗 |
| **`unknown`** | 送出後に ACK 欠落・切断などで結果不明。**別 ID として自動再送しない** |
| **欠落デルタ** | `frame` の tick が飛んだ状態。再送しない。ローカル entity 表は **unknown** → `snapshot` 取り直し |

確実配送（sendTo 相当・event ID・ACK）は **未設置**。編集・インベントリ・課金が載るときに本表へ行を足す。語彙だけ先に固定する。

## 現行キー対応表

キー式: `alchemy/dev/room/{room_id}/{wire_cap}/…`（x0017 / x004e）。Zenoh payload は **Room 鍵 AEAD**（x0069 / **x007e**: `nonce||ct`；AAD `alchemy/aead/v2|{room_id}|{epoch}|{kind}`）。開封失敗は即 discard。鍵には寿命があり（visibility 縮小・定期・owner rotate）、旧 epoch の平文は新鍵では読めない。host は Token TTL 相当で **現行+直前 1 世代**のみ dual-open；client は epoch 前進を **KeyStale**（再 Join）として扱う。

| キー / 経路 | クラス | 保証する | 保証しない |
|:---|:---|:---|:---|
| `…/frame` | **latest**（デルタ・FlatBuffers `FrameDelta` · s-899） | 届いたデルタを **ciphertext 上限 → AEAD 開封**（x0069）→ **長さ検査（`72..=MAX_FRAME_BYTES`）→ ドメインヘッダ `"ALCHFD01"` 一致 → 外側 64B Ed25519 `host_sig` 検証 → `"ALFD"` + FlatBuffers Verifier（`root_with_opts`）& `decode_limits`（x003b）& finite/非ゼロ quat（TRS 含む・x0029）→ tick 規則** の後にゼロコピー適用できる。**publish された tick は連番**（空は未送かつ未加算）。回転/scale 変化も upsert。host dual-publish の **tick 正本キー**（Spatial Interest 中も Room put は fail-closed）。client **既定は非購読**（x00c5 cell 本線）；`ALCHEMY_ROOM_FRAME=1` 時のみ本キーを購読 | 物理 Hz ごとの空 tick・欠落の再送；`wire_cap` 秘匿；既定 client の Room frame 受信；旧ピン Protobuf デルタとの同時運用 |
| `…/frame/cell/{cx}_{cy}_{cz}` | **latest**（デルタ） | **x00c0 / x00c2**: host が Room `…/frame` 成功後、dirty upsert を `CellId` でバケットし非空セルへ **セル別密封** soft-put（同一 `net_tick`；**x00c2** は境界横断・Room removes 時に旧セルへセルスコープ `removes` も soft-put；Room `removes` に含まれる id は cell upsert しない；単一 frame upserts∩removes は remove 勝ち；cell `FrameDelta` の `acked` / `visual_overrides` は空（s-1205 専用キー）；seal/put は soft-fail）。ACL は `…/frame/cell/*` 明示。**x00c3**: `decide_cell_frame_tick` で同一 tick の複数セルを合流（同一 frame 交差は remove 勝ち；跨 cell は **当該 id の remove-only** に upsert guard；境界横断は Room 無しで収束；詳細 [x00c3](../.workspace/roadmap/slices/x00c3-multi-cell-same-tick-merge.md)）。**x0107 回復**: 占有セルへ ≤1Hz **キーフレーム**（`last_sent` occupied roster + exit removes vs `last_keyframe_ids`）。**attempt** gate は試行時に進み（empty-delta 空 Room 運搬の洪水防止）、名簿（`last_keyframe_ids`）は成功 soft-put 時のみ更新。empty-delta の空 Room put はキーフレーム運搬のみ（≤1Hz attempt）。**購読契約（[x00c6](../.workspace/roadmap/slices/x00c6-spatial-interest-vr-delivery-contract.md) / [spatial_interest.md](../.workspace/roadmap/spatial_interest.md) §5）**: client 既定本線は wire `local_user_root` 中心 **Moore 3³ の per-key subscriber（≤27）**（ヒステリシス差分 resub）；Room `…/frame` は非購読（`ALCHEMY_ROOM_FRAME=1` で Room のみ）；gap→resync と **Interest enter** は **Room `…/snapshot`** get（enter は `enter_snapshot_pending` で **cooldown 遅延・破棄しない**；gap 成功時は pending クリア）；Interest exit prune（snapshot と同一 lock／AOI 変更時）＋ **x0107 低頻度定期 prune**（AOI 不変でも Moore(+lod) 外ゴースト除去）；自アバター表示は x00ab prediction（NeedResync 中も Intent/予測継続・別スレッド）。`frame_cell_wildcard_key`（`cell/*`）と Moore `|` union は本線外（debug/ACL/テスト）。`ALCHEMY_CELL_FRAME` は legacy | cell put 到達；独立 tick；cell 別 snapshot；セル連番；キーフレーム間隔未満の欠落即時修復；dual-publish 停止；フルメッシュ廃止；既定本線としての `cell/*`；Moore `|` union 配送；評価のサンプル同期・サブ 250ms 精度；AOI 外の連続可視；同一キー環拡大での間引き（Avatar sync LOD 案 A） |
| `…/frame/lod/{lx}_{ly}_{lz}` | **latest**（間引き名簿） | **[x00c7](../.workspace/roadmap/slices/x00c7-avatar-sync-lod-mid-band.md) / [spatial_interest.md](../.workspace/roadmap/spatial_interest.md) §6**: 中距離 Avatar **sync** LOD。`LodCell = floor_div(CellId, LOD_CELL_STRIDE)`（stride=3）。host は occupied **user_root 名簿**を LodCell バケットし **≤5 Hz** soft-put（前回集合との差分で **exit removes**／空 LodCell は remove-only；成功 put 時のみレート更新）。client は LodCell Moore ≤27；**near 優先**；lod removes 適用；epoch は `ingest_applied_world_poses`（**pose のみ・jitter 非接触**；drain 単位で 1 回）。同一 drain は **tick 昇順**のあと **同一 tick LodCell 横断 upsert guard 合流**（x00c3 相当；within-frame upsert∩remove → remove wins）。Interest enter/exit（Room snapshot）は near のみ | lod put 到達；lod 専用 snapshot；dirty デルタ意味；軌跡完全再生；世界 mesh / Grab の lod 同梱；描画 LOD / ボーン；CCU 拡大；dual-publish 停止 |
| `…/visual_overrides` | **latest**（Room 単位の全件置換 · s-1205） | host が publish 許可の net sample 後に **変化時** soft-put（最短間隔 33ms；上限内の変化は次送信で最新を載せる）。平文は Protobuf `VisualOverridesState`（`tick` / `host_time_ms` / `sim_tick` / 全 `visual_overrides` / Room 全体の `acked_intent_seq` / `host_sig`）。受信は **ciphertext 上限 → AEAD `AeadKind::VisualOverrides` → decode_limits → `host_sig`** のあと全件置換。物体が静止して Room/cell デルタが空でも上書きと ack の変化が届く。`…/snapshot` は従来どおり `RenderFrame.visual_overrides` で復元 | 送信頻度の下限保証；欠落の再送；lod への同梱；永続化 |
| `…/grab_correct/{slot}` | **latest**（掴み Intent 中の参加者 · s-1205） | host は掴み Intent を出しているスロットごとに、同一メッセージへ `tick`・当該スロット ack・対象 `entity_id`・存在フラグ・pose・`holder` を載せて soft-put。対象は Intent の `grab_entity_id`。host が掴みを拒否しても物体状態を含め、物体が無ければ `exists=false`。受信は **AEAD `AeadKind::GrabCorrect` → decode_limits → `host_sig` → 自スロット一致** のあと、セル本線の掴み補正をこのメッセージだけで行う | 掴んでいない参加者への毎 tick ack；put 到達；セル到着順への依存 |
| `…/snapshot` | **request/response**（フル pose） | late join / tick 欠落再同期 / **Interest enter 収束**（x00c6: pending で遅延・破棄しない；gap snapshot 成功でも enter 需要を満たす）で entity 表を置換収束（AEAD 開封後 `upserts` 非空・TRS 同スキーマ；**decode 上限** x003b）。欠落・AOI enter の正本は **Room** snapshot（セル分割しない；Interest 経路は同一 lock で Moore 外 prune）。client get は Zenoh 既定 10s を使わず **≤500ms** で打ち切り（成功 reply で停止；失敗は Manifest / gap 再試行） | 連続 query のレート・空応答時の即時成功；cell / lod 別 snapshot；AOI 外軌跡の再生 |
| `…/sim_state` | **request/response**（量子化なし完全状態） | 計画的 handover: Room AEAD（`AeadKind::SimState`）→ decode 上限 → `protocol_pin` → `host_sig` → 検疫後に物理再開（x00b0 / §4.8）。host ACL のみ | guest query；crash 時の完全復元；`drot` 復元；連続 query レート |
| `…/manifest` | **latest**（低頻度＋再送）＋冷入室 **request/response**（同一キー queryable） | **put**: 届いた最新を **ciphertext 上限 → AEAD 開封 → decode → count/string 上限 → `protocol_pin` → `room_id` → `world_seal`（blake3）→ `host_attestation` → `(host_generation, revision)` 単調ゲート** の順で検証後に採用（x0026 / x003a / **x003b** / **x0069**）。**同一 generation 内は `host_pub` 固定**（不一致・鍵欠落は discard）。entries が配置・Grab・mesh・**初期 TRS** の定義正本（x0027 / x002c）。host は seal / attestation を TTL 80% で更新し、失敗時は公開停止。**GET**: join/rejoin 直後に現正本を一回取得できる（AEAD kind・検証パイプラインは put と同一；credential hard expiry / 空 body は `reply_err`）。client は Zenoh 既定 10s を使わず **≤500ms** で打ち切る単発 GET；Accept で reply 打ち切り；失敗・timeout・JWKS 空／hard-stale・旧 host（queryable なし）は put フォールバック（JoinAssist / 約 5s republish）。GET は put drain **前**に直列（上限 timeout） | shared-sim / EntityKind・put 欠落の補完廃止・適用完了 ACK・stale seal の継続公開・二重 host の generation フリップフロップ UX；連続 query レート；GET 再試行；router max-payload；トピック名秘匿；credential 前／boot fetch 中の GET 成功；zero-block put drain |
| world `GET …/scene` | **request/response**（HTTP） | host が Room 作成後に DemoScene（初期 quat/scale 含む）を取得し Rapier / Manifest の入力にする（x0027 / x002c） | guest 取得・シーン編集・collider の非一様リサイズ |
| `…/presence` | **latest**（低頻度） | 届いた割当表を **AEAD 開封**（x0069）+ **byte/count 上限**（x003b）+ pin + **`host_sig`**（attested `host_pub`）+ **Manifest `host_generation` 一致 / revision 単調** 後に採用（x0025 / x003a）。Presence 単独で generation を上げない | world 署名・途中欠落の補完 |
| `…/input` | **best-effort Intent** | host が **AEAD 開封**（x0069）+ **byte/token 上限**（x003b）後に受理した Intent について `intent_seq` 単調。bind 時 `role`→caps で move/grab/leave をマスク（x002a） | put 成功＝適用成功、ACK、確実配送、caps のワイヤ明示 |
| `…/scrub` | **best-effort latest**（Inspector POS 揮発） | **x012a**: client `InspectorPosScrub`（Room AEAD `AeadKind::InspectorScrub` + session Ed25519）。host は Session 束縛確認後、**Frame 一時 pose overlay**（dirty 軸のみ・TTL）。Grab `holder` 占有 entity は **POS/ROT discard**；**SCALE-only は適用可**（Desktop Shift+wheel プレビュー · s-696）。CRDT / SoftLease / sparse / `…/edit` には載せない。離し確定は従来どおり `…/edit` SetField | 軌跡完全再生・確実配送・guest↔guest 直購読・SoftLease ゲート・XR スクラブ本配線 |
| `…/audio/{sender_sub}` | **best-effort stream**（音声フレーム + ~1 s チェックポイント） | **x0149（契約のみ）**: Room AEAD `AeadKind::Audio` / `AudioCheckpoint`（別 AAD 種別）+ 送信者 Ed25519（`alchemy/audio/v1\|…` / `alchemy/audio-ckpt/v1\|…` カノニカルバイト列）。`room_id` / `sender_sub` / `session_pub` / `epoch` は署名対象だがワイヤ非搭載で受信側が再構成。キー式セグメントは経路ヒントで、真正性は署名。全フレームが揃った区間のみチェックポイント照合可。**受信順**: 封筒サイズ上限 → `open_audio_envelope_into`（Audio→AudioCheckpoint を試行し種別と開封 epoch を返す）→ `decode_audio_frame_view_checked`（ゼロコピー）/ `decode_audio_checkpoint_checked` → 署名検証（キー式 `sender_sub`・Presence `session_pub`・開封 epoch で再構成）→ 収集・`audit_checkpoint` | 実音声経路・`zenohd` ACL（x014d）・欠落原因・チェックポイント未着の補完・ライブ計算正当性・会話全体の完全性 |
| `…/edit` | **提案 + 確定**（同一キー・別 AEAD kind） | client `EditProposal` → host 検証 → overlay CAS → Ready enqueue 後に `EditCommit`（`scene_rev` = packed overlay `RoomScene.revision`）。client は `host_pub` 必須で `host_sig` 検証（fail-closed）。Spawn/Despawn のみ（x00b2） | Reparent/SetField；inventory dual-subscribe の EditCommit；snapshot gap；旧キー削除 |
| `…/inventory/spawn` / `…/inventory/despawn` | **best-effort control**（dual-subscribe） | x00b2 以降も host が購読（互換）。本線 publish は `…/edit` | 新規 client 本線 |
| `…/host_control` | **best-effort command**（既定 OFF） | `ALCHEMY_HOST_CONTROL=1` のとき到達は best-effort | 認証・ACK |
| `…/alive/{sub}/{jti}` | liveliness | Delete で host が jti 一致時 reclaim（x0022） | WAN ACL・他人 Delete の完全防御 |
| assets HTTP CAS | **Blob（参照）** | blake3 参照の取得は assets 層の契約 | Zenoh 上の Blob 配送 |

## `frame` 欠落と再同期（D3）

`frame` は latest デルタであり、**欠けた tick の再送はしない**。

### host（ワイヤ tick の付け方）

- 空デルタ（upsert/remove なし）は原則 **publish しない**（そのとき **`net_tick` も進めない** · x0024）
- **例外（x0107）**: cell キーフレーム **attempt** gate（≤1Hz）が開いており占有／exit があるときだけ、キーフレーム運搬として空 Room put で tick を進める。attempt は soft-put 成否に関わらず進む（全失敗でも物理 Hz で Room を連発しない）。名簿更新は成功 put 時のみ
- したがって **publish された frame 同士の tick は連番**（`FRAME_TICK_GAP_RESYNC = 1` と整合）
- snapshot キャッシュの pose は空スキップ中も更新してよいが、**tick は最後に publish した値**（次の未 publish `net_tick` を載せない）。未 publish だと DropStale で直後のデルタが死ぬ
- まだ一度も publish していない間は、空ホールドで ready snapshot を作らない（`upserts` 空のまま → `reply_err`）

### client

| client 状態 | 動作 |
|:---|:---|
| `tick <= last` | 捨てる（snapshot 適用後も同じ） |
| `last < tick <= last + FRAME_TICK_GAP_RESYNC` | デルタ適用（既定 `FRAME_TICK_GAP_RESYNC = 1` → 連番のみ） |
| `tick > last + FRAME_TICK_GAP_RESYNC` | デルタ未適用。ローカルは unknown → `…/snapshot` get で置換 |

**禁止するのは「未 publish の次 `net_tick`」を snapshot に載せること**（空ホールド中）。publish 直前にキャッシュへ同じ tick を書き、直後に同 tick のデルタを put するのは許容（フル pose のため、client が同 tick を DropStale しても欠落にはならない）。あってはならないのは、空スキップ中に **これから送る予定の tick** を snapshot だけが先に広告し、後続デルタが同番号で死ぬケース。

gap → snapshot の client クールダウン **500ms は `fetch_snapshot` の成否共通**（失敗しても次の gap 再試行まで同じ待ち。負荷抑制のための意図）。

host の snapshot queryable 契約は x0023 のまま（空 `upserts` は未準備 `reply_err`）。

定数: [`FRAME_TICK_GAP_RESYNC`](src/lib.rs)（`alchemy-protocol`）。

## 上限・診断（測っていない値は null）

| 項目 | 値 |
|:---|:---|
| `FRAME_TICK_GAP_RESYNC` | `1`（**publish された** frame の連番必須） |
| 論理メッセージ上限（バイト） | null |
| snapshot / Manifest GET timeout | client **≤500ms**（Zenoh `queries_default_timeout` 10s は使わない）。join 初回は Manifest GET → snapshot get（各 ≤500ms）。Manifest GET 失敗は put（JoinAssist / host 約 5s republish）。gap の client クールダウン **500ms・成否共通**（失敗時も 500ms 待つ） |
| 経路別送受信数 / 再送 / 待ち行列 / RTT | null（未計測） |

## 将来行（まだ作らない）

| 想定経路 | クラス | メモ |
|:---|:---|:---|
| 編集 / インベントリ / 課金 | 確実配送 | event ID・世代（jti）固定・`not-sent`/`unknown`。ACK は「受け付け」まで |
| 参加者向け一回通知 | event | 途中参加には再生しない |
| tracking / anim / 描画 LOD | 別予算 | `RenderFrame` にボーンを混ぜない。sync LOD（`frame/lod`）と溶融しない（x00c7） |

## 関連

- Wire 型・キーヘルパ: [`src/lib.rs`](src/lib.rs)
- Architecture 要約: [`.workspace/0_doc/architecture/protocol.md`](../.workspace/0_doc/architecture/protocol.md)
- Slice: [x0024-delivery-class.md](../.workspace/roadmap/slices/x0024-delivery-class.md)
