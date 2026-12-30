# protocol（alchemy-protocol）

> **正本**: [`protocol/`](../../../protocol/)  
> **配送契約**: [`protocol/peer-delivery.md`](../../../protocol/peer-delivery.md)（x0024）  
> **PROTOCOL_PIN**: `alchemy-protocol/0.31.0-s1205`（cell 本線向け専用キー `…/visual_overrides` / `…/grab_correct/{slot}` · s-1205；前ピン `0.30.0-s899` は Manifest/Presence で拒否。30Hz `…/frame*` デルタは FlatBuffers `FrameDelta`＋ドメイン分離付き外側 Ed25519 署名 `[host_sig(64B) || "ALCHFD01" || fb_payload]` · s-899；`…/snapshot` は Protobuf `RenderFrame` 維持。`RenderFrame.visual_overrides` が `frame_signing_bytes` に入る · s24；`InputEvent.grab_rot_{x,y,z,w}` · s-562；`PresenceAssignment.session_pub` + 音声ワイヤ `AudioFrame` / `AudioCheckpoint` on `…/audio/{sender_sub}` · x0149；`InspectorPosScrub` on `…/scrub` · x012a；`EditCommit.lease_holder_actor_id` SoftLease 見える化 · x00f3；`EditCommit.op_chain_hash` / `host_epoch` + `…/edit_log` catchup · S16；`SceneSnapshot` on snapshot/`SimState` · S8/S12；`DualAstNodeState` · S20/S24；`SceneEntry.parent_entity_id` + Save 時 parent/SetField 永続 · x00b8；`EditSave` overlay→canonical · x00b7；`EditSpawn.spawn_ticket` · x00b5；ライブ Reparent/SetField + `RenderFrame.scene_rev` · x00b3；12 種 `EditOp`（Spawn〜SpawnPrefab）+ 原子バッチ · S1–S13；`…/edit` · x00b2；`sim_tick` / `holder` / `release_*` · x00af；user_root 帯高位化 · x009b；制御面 session 署名 + HTTP PoP · x0081；x003b decode limits / x0055 ItemRef 草案は pin 非対象）。**x00b9**: ワイヤ `EditSpawn` 形は維持；`POST …/scene/save` JSON に `spawns`/`despawns`/`components`（PIN 非バンプ）

## 置き場の方針

スーパープロジェクト直下の **独立クレート**。client submodule 化後もここ（または将来の `alchemy-protocol` リポ）に置き、client / host-server / Elixir サーバが参照する。

client workspace からは `path = "../protocol"` で依存する（`client` の中には埋め込まない）。

## 保証すること / しないこと

| 保証する | 保証しない |
|:---|:---|
| `SceneManifest` / `FrameDelta`（30Hz FlatBuffers デルタ；物理 60Hz）/ `RenderFrame`（`…/snapshot` フル置換）/ `InputEvent` / `PresenceState` の encode / decode | 本格ビット圧縮・予測符号化 |
| `PROTOCOL_PIN` を Manifest / Presence に載せ、不一致検出可能（x0023） | フル DrawCommand 体系・多世代同時運用 |
| f64 空間座標（描画境界） | tracking（audio は x0149 でワイヤ契約のみ；キャプチャ / Opus 実行は後続） |
| Intent: Ed25519 `session_pub` / `intent_seq` / `intent_sig` + 任意 `room_token`（bind 時）（x0023） | Token JWKS 検証そのもの（host-server） |
| Frame / Presence: `host_sig` + Manifest `host_pub`（HostAttestation）+ Manifest **`world_seal`**（x0026） | テナント名前空間 |
| `(host_generation, revision)` 単調ゲート（x003a）— 後退は discard；同一 gen 内 `host_pub` 固定；generation 上昇は world 証明のみ | 完全な host handoff UX / Wake-on-Join；二重 host の generation フリップフロップ |
| class 別 decode byte / count 上限（x003b）— 超過は drop（OOM 回避） | router max-payload / per-peer QoS |
| cargo-fuzz 短時間スモーク（x004c）— Manifest/Frame/Presence/Input checked decode（CI `-max_len=8192`） | 長時間キャンペーン；Windows MSVC libFuzzer；**byte gate 超過は単体テスト** |
| Scene 分類の薄いヘルパ（`USER_ROOT_ENTITY_FIRST=0x1000_0000` / `USER_ROOT_SLOTS_MAX` DoS 天井 / `scene_entry_is_*`）+ **部屋容量は Manifest entries**（`user_root_slots_from_entries`・x004d / x009b） | 実行側 SoA・XPBD（→ `alchemy-shared-sim` / host-server・x0030 / x0093）；`USER_ROOT_SLOTS_MAX` 超 |
| `SceneEntry` の `half_extent` / `flags`（`SCENE_FLAG_GRABBABLE`）/ rgba / **初期 quat+scale**（x0027 / x002c）— 配置・Grab・mesh・初期 TRS の定義正本 | UGC 編集 UI・コライダーの非一様リサイズ |
| 配送クラス表（[`peer-delivery.md`](../../../protocol/peer-delivery.md)）+ `decide_frame_tick` / `decide_room_frame_tick` / `decide_cell_frame_tick` / `FRAME_TICK_GAP_RESYNC`（x0024 / x00c0 / x00c3） | 確実配送 ACK / event ID チャネル・欠落デルタの再送 |
| Manifest / frame / presence / host_control / snapshot のキー式ヘルパ + `validate_room_id` + **`wire_cap`（x004e）** | テナント名前空間 `alchemy/tenant/…`；防御の残りは [trust-boundary.md](trust-boundary.md) |
| `LocomotionConfig`（World 定義の active mode） | モジュール一覧 UI / 抑制ソース |
| `DEFAULT_MOVE_SPEED`（host / Settings 表示の共有既定） | client 永続設定・仮想キーボード編集 |
| `PresenceState`（`sub`→user_root entity）+ `InputEvent.leave` + liveliness キーヘルパ（x0019 / x0022） | DoS 天井超の動的スケール / WAN liveliness ACL |
| `item_ref::ItemRef`（x0055）— CAS `blake3` スポーン参照草案（serde JSON · `schema_version=1` · `kind` tag · **常に小文字 hex**）。正規経路は `blake3` / `decode_json` / `Deserialize`。**PROTOCOL_PIN 非 bump**（ワイヤ未載荷） | `repo@rev`（→ x0063）；Manifest / Frame / Intent 載荷；spawn / Grant 実行；struct literal の無検証組み立て |
| `MESH_RENDERER_MATERIALS = 700`（s-1103）— `MeshRenderer` 新帯域（`k = 7`・`700..=799`）の `u64` LE `ComponentRef` 配列（最大 `MAX_MESH_MATERIAL_SLOTS = 16`・空配列許可・8B 非倍数／上限超過は fail-closed 拒否；`PROTOCOL_PIN` 非 bump・凍結帯域 `MESH_RENDERER_MATERIAL = 64` 維持） | 17 スロット以上の単一メッシュ対応；`PROTOCOL_PIN` バンプ |
| Room AEAD AAD v2（x007e）: `alchemy/aead/v2\|{room_id}\|{epoch}\|{kind}` + `open_current_or_prev` | 3 世代以上の dual-open；参加者間の鍵 forward 秘匿 |

## メッセージ

### SceneManifest（`proto/scene_manifest.proto`）— 低頻度 + x0009 loco + x0023 / x0025 / x0027 / x002c

- `SceneManifest { room_id, revision, entries[], locomotion, protocol_pin, host_pub, host_attestation, world_seal, host_generation }`
- `SceneEntry { entity_id, blake3 (hex), x,y,z, half_extent, flags, r,g,b,a, qx..qw, sx,sy,sz }`
  - **分類優先（host/client 共通・`scene_entry_is_box`）:** (1) `USER_ROOT_*` ID 帯 → Presence spawn (2) `blake3` 非空 → **mesh のみ**（同居の `half_extent`/Grab flags は box 経路で無視）(3) `half_extent > 0` → 直方体の描画/コリジョン (4) `flags & SCENE_FLAG_GRABBABLE` → Grab 可＝Dynamic、非 Grab box＝Fixed 静的ジオメトリ
  - **Presence 容量（x004d / x009b）:** 連続 `entity_id` `FIRST..FIRST+n-1`（`FIRST=0x1000_0000`）の user_root entries 本数 `n`（`1..=USER_ROOT_SLOTS_MAX`）。protocol は先頭 ID + DoS 天井；部屋ごとの上限は world DemoScene / Manifest
  - **初期 TRS（x002c）:** quat xyzw（全ゼロ／非有限→identity）。scale（全ゼロ／非有限→`(1,1,1)`；一部ゼロは維持）。host は rotation を XPBD spawn に、scale を Frame Pose に載せる。**collider / host Grab 距離は `half_extent` 固定**（client OBB・描画は Frame scale）
- `LocomotionConfig { mode, move_speed }` — `UNSPECIFIED` → host は **Noclip**
- `LocomotionMode`: NOCLIP / FLY / WALK
- `protocol_pin` / `host_pub`（32B Ed25519）+ `host_attestation` + **`world_seal`**（world JWT・body blake3）+ **`host_generation`**: client は pin / seal / attestation / **gen·rev 後退**で **discard**（leave しない・x0038 / x003a）；Frame/Presence は attested `host_pub`（x0026）
- **ManifestSeal の hash 正本は world DB scene + attested host key + host_generation**（x0039 / x003a）。host 提出 `manifest_blake3` は照合のみ；不一致は seal 不可（署名 oracle 廃止）
- **host_generation**: HostAttestation / ManifestSeal claim とワイヤ一致。同一 generation 内は revision 単調非減少かつ **`host_pub` 固定**（不一致は discard）。generation 切替は world が認めた新鍵（handoff）のみ。world `claim_host_generation` は CAS（二重 host 起動を脅威に含む）
- **定義の正本は world 発行 entries**（host は実行・配信、client は描画/Grab）。**GLB バイトは載せない**（assets-server CAS 参照のみ）

### FrameDelta（`fbs/frame_delta.fbs`）— 30Hz 高頻度デルタ（FlatBuffers・s-897 / s-899；物理 60Hz）

- 対象経路: `AeadKind::Frame` 上の 30Hz デルタ（`…/frame`・`…/frame/cell/*`・`…/frame/lod/*`；host `NET_HZ=30`・物理 `PHYSICS_HZ=60`）。`…/snapshot`（`AeadKind::Snapshot`・`SceneSnapshot` 内包）は引き続き下記 Protobuf `RenderFrame` を維持
- 平文エンベロープ（Room 鍵 AEAD の内側）: `[host_sig(64B) || domain_hdr(8B = "ALCHFD01") || fb_payload]`（固定ヘッダ 72B・8B 境界）。Ed25519 署名対象は `&plain[64..]`（`domain_hdr || fb_payload`）で、再シリアライズ・`clone` なしのゼロコピー署名／検証
- `EntityPose`（104B）・`VisualOverride`（24B）は 8B アライン・パディングゼロの固定長 `struct` 配列、`file_identifier "ALFD"`。受信側は `AEAD 復号 → 長さ検査（72..=MAX_FRAME_BYTES）→ domain_hdr 一致 → 外側 64B Ed25519 署名検証 → file_identifier "ALFD" & FlatBuffers Verifier（root_with_opts・root_unchecked 禁止）& decode_limits & finite/非ゼロ quat → ゼロコピー適用` の fail-closed 順を強制
- デルタ規則: 静止 Entity は `upserts` に載せない（回転 / scale 変化も upsert）。host は空デルタで `net_tick` を進めない。client は `FRAME_TICK_GAP_RESYNC`（既定 1）超過で適用せず `…/snapshot` へ再同期（x0024）
- `PROTOCOL_PIN` は `0.31.0-s1205`（前ピン `0.30.0-s899` は Manifest/Presence 入口で fail-closed 拒否；デュアルプロトコル同時運用は非保証）。cell / lod `FrameDelta` の `acked_intent_seq` / `visual_overrides` は空のまま（s-1205）

### RenderFrame（`proto/render_frame.proto`）— `…/snapshot` フル置換 + 署名（x0023）+ TRS（x0029）+ S8/S16/S24

- `RenderFrame { tick, host_time_ms, upserts[], removes[], host_sig, scene_rev?, scene_snapshot?, visual_overrides[] }`
- `Entity { id, x,y,z, r,g,b,a, qx,qy,qz,qw, sx,sy,sz }`（位置・色・**単位 quat xyzw**・**scale**。すべて描画境界は double / float 明示）
  - quat: 発行側は未使用時も identity `(0,0,0,1)`（proto3 ゼロ quat は不正）
  - scale: identity `(1,1,1)`。全ゼロは unset → 消費側は `(1,1,1)`。box 見た目 = Manifest `half_extent*2` × Frame scale
- late join / **tick 欠落再同期**の `…/snapshot` queryable で全 Entity upsert と任意 `SceneSnapshot` を返す。snapshot キャッシュ tick は **最後に publish した `FrameDelta` の tick**（次の未送 `net_tick` 禁止）
- Snapshot 成功条件: **`upserts` 非空**（空は未準備。host は `reply_err`）。client は snapshot に tick ゲートをかけない
- **`SceneSnapshot`（field 10・S8）:** `…/snapshot` 応答および `SimState` に載せる疎 SceneStore（`host_epoch` / `room_seq` / `op_chain_hash` / nodes / components / `duplicate_origins`）。30Hz デルタには載せない
- **`SnapshotQueryRequest`（P1-1・additive）:** 任意の `…/snapshot` get payload（`session_pub` 32B）。欠落は匿名 soft bucket。`PROTOCOL_PIN` 非対象（`host_sig` 非関与）
- **`visual_overrides`（field 11・S24）:** Dual-AST Ring2 の揮発上書き（LightIntensity / MaterialEmissive）。`…/snapshot` では `frame_signing_bytes` に含まれる（30Hz デルタでは `FrameDelta.visual_overrides` として外側署名対象。cell 本線のライブ配送は s-1205 の `VisualOverridesState`）
- **`VisualOverridesState`（s-1205）:** `…/visual_overrides` 上の Room 単位全件置換。`host_sig` 対象。cell 本線 client が購読
- **`GrabCorrect`（s-1205）:** `…/grab_correct/{slot}` 上の掴み補正。同一メッセージに tick / ack / 対象 pose / holder
- `host_sig`: Protobuf encode（`host_sig` 空の `frame_signing_bytes`）を host 秘密鍵で署名
- entity id は Manifest entries 由来（デモ: Coin=`1`、user_root=`0x1000_0000..`＝entries 本数、grabbable boxes=`10..18`）。Presence 容量は連続 user_root entries（protocol DoS 天井 `USER_ROOT_SLOTS_MAX`・x004d / x009b）。client/host は ID 帯ハードコードで Grab しない（x0027）

### EditProposal / EditCommit（`proto/edit.proto`）— x00b2〜 + S5–S16

- `EditProposal { session_pub, control_seq, base_scene_rev, op_id, ops[], sig, room_id }` — client → `…/edit`（`AeadKind::EditProposal`）
- `EditOp` oneof（12 種）: `spawn` / `despawn` / `reparent` / `set_field` / `save` / `attach_component` / `detach_component` / `set_component_enabled` / `duplicate` / `create_node` / `restore_from_trash` / `spawn_prefab`。バッチは `repeated`（上限 32・分類は host）
- `EditCommit { scene_rev, op_id, author_session_pub, accepted, reject_reason, ops[], host_sig, lease_holder_actor_id, op_chain_hash, host_epoch }` — host 署名。reject 時 tip 非巻戻し。`op_chain_hash` は受理後の BLAKE3 tip（32B）
- `EditCatchupRequest` / `EditCatchupResponse` on `…/edit_log`（S16）: 連続受理コミット or `snapshot_required`
- 権限・検証・失敗時の正本: [trust-boundary.md](trust-boundary.md) 編集 op 表

### SimState / PlannedHandover（`proto/sim_state.proto`）— x00b0 + S12/S20/S24

- `SimState` に `scene_snapshot`（S12）と `dual_ast_states[]`（`DualAstNodeState`・S20/S24）を載せる
- host は `PlannedHandoverBundle`（物理 + SceneSnapshot + duplicate 出所 + Dual-AST 実行状態）を 1 単位で封緘。受信側は quarantine 後にのみ適用。**P1-4:** 期待 `op_chain_hash` は env `ALCHEMY_EXPECTED_OP_CHAIN_HASH`（world/supervisor 注入想定・HTTP 永続と HostSupervisor 結線は未）；tip 進行時は必須。Planned の `scene_snapshot` 欠落は起動停止。CrashPromote は `select_best_crash_scene_candidate` 経由（生存ピア複数収集は未）

### InputEvent（`proto/input_events.proto`）— Intent + session（x0023）+ capability（x002a）

- `InputEvent { room_token, client_time_ms, move_*, buttons, grab_*, aim_*, grab_rot_*, leave, session_pub, intent_seq, intent_sig }`（`grab_rot_{x,y,z,w}` は Grab 中のワールド単位回転 quat。未指定・全ゼロ時は回転維持；`INTENT_GRAB` なし時は `mask_intent` で 0 クリア · s-562）
- **Bind**: 有効 JWT（`cnf.spk` 必須・x003e）+ `session_pub`(32) が `cnf.spk` と一致 + 単調 `intent_seq` + `intent_sig`(64)。host は **同一 `sub` の他 pub を破棄**して pubkey→`(sub,jti,caps)` を記録（同一鍵の後勝ち・1 session/sub）
- **Steady**: `room_token` 空。同じ `session_pub` + 進んだ `seq` + 有効 sig のみ受理（バスで拾った JWT だけではなりすませない）
- **再 bind**: host 世代交代 → 新鍵は pending に保持し、旧鍵+旧 Token で Intent 継続 → Token 到着後に鍵+Token を一括 swap（x003e）；Presence reclaim → 同じ鍵で Token 付き Intent を再開
- `leave=true`: セッション検証後に即 `reclaim_sub`（`INTENT_LEAVE` が無い caps では無視）
- `move_*` は正規化 Intent（典型 ~-1..1；Desktop Shift sprint は最大 2.0 · s-694）。host が magnitude clamp 後に `move_speed` でスケール
- `DEFAULT_MOVE_SPEED = 4.0`

### Role → capability（x002a・proto 外）

`alchemy_protocol::sim_capability`（PIN 不変）。Room Token `role` → bitset。

| bit | guest | host | 強制 |
|:---|:---|:---|:---|
| `INTENT_MOVE` / `GRAB` / `LEAVE` | ✓ | ✓ | host bind 保存 → Intent 適用前 `mask_intent` |
| `HTTP_SCENE` / `ATTEST` / `SEAL` | ✗ | ✓ | world-server 既存 host Token ゲート（表と対応） |

未知 role → caps `0`（Intent bind 拒否）。JWT/Presence への caps 載せは非保証。  
caps は **Intent bind 時に凍結**（再 bind まで role 変更を見ない）。  
HTTP_* の実行側は world の `role == "host"`（Elixir）。表の正本は本節 / `sim_capability`。

### PresenceState（`proto/presence.proto`）— x0015・低頻度（解放は x0016 / x0019 / x0022 / x0025）

- `PresenceState { revision, assignments[], protocol_pin, host_sig, host_generation }`
- `PresenceAssignment { sub, entity_id, session_pub }` — occupied のみ。`session_pub`（x0149・任意 32B）は音声送信者署名の公開鍵；host 配線は x014d（空 = 未告知）
- client は pin 不一致・`host_sig` 失敗・**Manifest generation 不一致 / revision 後退**を拒否（x0025 / x003a）；自 `sub` で `entity_id` を解決。Presence 単独で generation を上げない
- host 解放: **Leave** / **liveliness Delete（`sub`+`jti`）** + Intent TTL 3s

## キー式ヘルパ（x0017 + x0022 liveliness + x0023 snapshot + x004e wire_cap + x006d/x007b inventory）

式: `alchemy/dev/room/{room_id}/{wire_cap}/{manifest|frame|frame/cell/{cx}_{cy}_{cz}|frame/lod/{lx}_{ly}_{lz}|visual_overrides|grab_correct/{slot}|input|presence|host_control|snapshot|sim_state|edit|edit_log|audio/{sender_sub}|inventory/spawn|inventory/despawn|alive/{sub}/{jti}}`。  
`*_KEY_LOCAL` は `room_id=local` + fixture `LOCAL_WIRE_CAP` の別名。host/client は `ROOM_ID` + Token の `wire_cap` を `validate_*` してから `*_key` で declare する。

| 定数 / 関数 | 既定 |
|:---|:---|
| `LOCAL_WIRE_CAP` | fixture cap（実 room は world 発行） |
| `MANIFEST_KEY_LOCAL` / `manifest_key(room_id, wire_cap)` | `…/local/{LOCAL_WIRE_CAP}/manifest` |
| `FRAME_KEY_LOCAL` / `frame_key(room_id, wire_cap)` | `…/frame`（tick 正本） |
| `FRAME_CELL_KEY_LOCAL_ORIGIN` / `frame_cell_key` / `format_cell_id_segment` / `frame_cell_wildcard_key` / `decide_cell_frame_tick` / `decide_room_frame_tick` / `ROOM_FRAME_SUB_ENV` / `room_frame_sub_enabled*` | `…/frame/cell/{cx}_{cy}_{cz}`（**x00c0/x00c2** host soft-put；**x00c3** 多 cell 合流；**x00c6** 既定購読は per-key Moore；`frame_cell_wildcard_key` は debug/ACL；`ALCHEMY_ROOM_FRAME` で Room オプトアウト） |
| `LOD_CELL_STRIDE` / `cell_to_lod_cell` / `frame_lod_key` / `frame_lod_wildcard_key`（**x00c7a**） | `…/frame/lod/{lx}_{ly}_{lz}`（`LodCell = floor_div(CellId, 3)`；中距離 sync LOD · user_root ≤5 Hz；WAN ACL `frame/lod/*` 明示） |
| `VISUAL_OVERRIDES_KEY_LOCAL` / `visual_overrides_key`（**s-1205**） | `…/visual_overrides`（Room 単位の上書き全件置換 + Room 全体 ack；host put のみ） |
| `GRAB_CORRECT_KEY_LOCAL_SLOT0` / `grab_correct_key` / `grab_correct_wildcard_key`（**s-1205**） | `…/grab_correct/{slot}`（掴み補正；WAN ACL `grab_correct/*` 明示） |
| `moore_neighborhood_cells` / `frame_cell_interest_keyexpr` | Moore 近傍ヘルパ / `|` union（本線外・テスト用；x00c6 本線は per-key ≤27。lod 購読も同ヘルパを LodCell に適用） |
| `CELL_FRAME_SUB_ENV` / `cell_frame_sub_enabled*`（**deprecated** · x00c5） | `ALCHEMY_CELL_FRAME`。モード選択には未使用（無視）。Room 退避は `ALCHEMY_ROOM_FRAME`。設定時は client が deprecate warn |
| `INPUT_KEY_LOCAL` / `input_key(room_id, wire_cap)` | `…/input` |
| `PRESENCE_KEY_LOCAL` / `presence_key(room_id, wire_cap)` | `…/presence` |
| `SNAPSHOT_KEY_LOCAL` / `snapshot_key(room_id, wire_cap)` | `…/snapshot` |
| `SIM_STATE_KEY_LOCAL` / `sim_state_key(room_id, wire_cap)` | `…/sim_state`（計画的 handover・x00b0） |
| `EDIT_KEY_LOCAL` / `edit_key` | `…/edit`（確定レーン提案・x00b2；EditCommit も同キー） |
| `edit_log_key(room_id, wire_cap)`（**S16**） | `…/edit_log`（増分 `EditCatchupRequest` / `EditCatchupResponse`） |
| `audio_key(room_id, wire_cap, sender_sub)` / `audio_wildcard_key` / `audio_sender_sub_from_key(room_id, wire_cap, key)` / `validate_audio_sender_sub`（**x0149**） | `…/audio/{sender_sub}` / `…/audio/*`。フレーム（`AeadKind::Audio`）とチェックポイント（`AeadKind::AudioCheckpoint`）が同キー。署名・カノニカルバイト列は `alchemy_protocol::audio_wire`、ベクタは `protocol/testdata/audio/` |
| `INVENTORY_SPAWN_KEY_LOCAL` / `inventory_spawn_key` | `…/inventory/spawn`（x006d / x0081；x00b2 以降 dual-subscribe） |
| `INVENTORY_DESPAWN_KEY_LOCAL` / `inventory_despawn_key` | `…/inventory/despawn`（x007b / x0081；x00b2 以降 dual-subscribe） |
| `HOST_CONTROL_KEY_LOCAL` / `host_control_key(room_id, wire_cap)` | `…/host_control` |
| `liveliness_key(room_id, wire_cap, sub, jti)` / `liveliness_wildcard` | `…/alive/{sub}/{jti}` / `…/alive/**` |
| `liveliness_binding_from_key` | `(sub, jti)`。単セグメント旧キーは拒否 |
| `validate_room_id` / `validate_wire_cap` | 非空・`/` なし・≤64・`[A-Za-z0-9_-]+` |
| `wire_crypto` | Intent / Frame の Ed25519 sign・verify |
