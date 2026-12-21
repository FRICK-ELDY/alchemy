# Alchemy — プラス点詳細（第1評価者 Claude Opus 5.5 / 2026-12-12）

> 評価対象コミット: `main` `460f83b`。前回（自系統）`85d06e2` から 243 コミット、PR #590〜#634。
> 継続項目は当日コードで存在を確認したうえで点を据え置き、同じ根拠での再加点はしない。今回新たに確認した設計は「新規」と付記する。
> 前回の減点を塞いだだけの修正（Custom 接続の TLS 既定化、`system_ui/mod.rs` の分割、world の fixture マウント、OpenSSL 版ゲートと前提ツール記載、`current/` の音声帯、通報クリップの tombstone、CAS 読取障害の 503 分離、オーバーレイ再投影）は加点しない。前回の提案を実装したもの（Dual-AST Kernel、EditCommit への `op_chain_hash` 搭載）は加点対象とした。
> 第2評価者（`gpt/`）の文書は参照していない。

## 採点基準

| 点数 | 基準 |
|:---:|:---|
| +1 | 正しく実装されている。問題はないが特筆するほどではない |
| +2 | 業界の一般的なベストプラクティスに沿った、良い設計判断 |
| +3 | 同規模・同種プロジェクトの平均を明確に上回る実装 |
| +4 | プロダクションレベルのゲームエンジン・OSSと比較しても遜色ない実装 |
| +5 | このクラスの個人プロジェクトでは見たことがないレベルの卓越した実装 |

| ブロック | 観点 | 小計 | 前回 | 増分 |
|:---|:---|---:|---:|---:|
| 運営側コア | auth-server | +33 | +33 | 0 |
| 運営側コア | assets-server | +45 | +43 | +2 |
| 運営側コア | world-server | +90 | +86 | +4 |
| 共通契約 | protocol/ | +58 | +53 | +5 |
| 共通契約 | client/shared-sim・client-core | +29 | +21 | +8 |
| ホスト端末 | client/host-server | +75 | +67 | +8 |
| ホスト端末 | client/app（音声クレート・HostSupervisor 含む） | +104 | +89 | +15 |
| ホスト端末 | launcher/ | 対象外（退役） | 対象外 | — |
| 転送・エッジ | relay-server / edge / relay-agent | +27 | +27 | 0 |
| 横断 | テスト戦略 | +49 | +43 | +6 |
| 横断 | 可観測性 | +13 | +13 | 0 |
| 横断 | エラーハンドリング | +9 | +9 | 0 |
| 横断 | 変更容易性・保守性 | +14 | +14 | 0 |
| 横断 | 開発者体験（DX） | +10 | +10 | 0 |
| 横断 | セキュリティ・配布可能性 | +18 | +18 | 0 |
| 横断 | プロジェクト全体設計 | +27 | +27 | 0 |
| | **合計** | **+601** | **+553** | **+48** |

---

## 技術評価層 — 運営側コア

### auth-server（アイデンティティ SSoT）

- **Refresh Token のファミリー回転・再利用検知、RS256 + `kid` + 検証鍵ローテ、多軸 RL、S2S 内部トークンの prod fail-closed、durable relation outbox、ToS 版ゲート、`age_tier` 導出、短窓 + 長窓 RL（継続）** `+33`
  > 前回の +29 / +2 / +1 / +1 を据え置き。期間中の変更は ash / phoenix のパッチ更新（#608 ほか）と x0154 Phase 2 の未成年 seed のみ。当日 auth 200 tests, 0 failures（`hex.audit` を除く診断実行）。
  > 対象ファイル: `auth-server/lib/auth/`, `auth-server/lib/auth_web/`

### assets-server（CAS・Quota・門番）

- **CAS の access 剥離と GET 門番、Quota 予約 → CAS put → 確定、検疫 Behaviour、BLAKE3 Port プール、s3 302、Origin Cert v2、Spatial VCS push、SpawnTicket、二軸 RL + PushGate（継続）** `+43`
  > 前回値を据え置き。当日 assets 261 tests（前回 251）, 0 failures（`hex.audit` を除く診断実行）。
  > 対象ファイル: `assets-server/lib/assets/`, `assets-server/lib/assets_web/`

- **Prefab v2 でサブツリー（ノード・コンポーネント・プロパティ）を保存できるようにし、各軸に上限を置いた（新規・S13）** `+2`
  > `prefab/payload.ex`（675 行）に `@schema_version_v2` を足し、`@max_subtree_nodes 64` / `@max_subtree_components 256` / `@max_subtree_props 32`（L22-27）で入力の増幅を抑える。v1 の「子参照の木」と後方互換を保ち、`local_id` の重複拒否・非有限 TRS 拒否は v1 と同じ門を通す。Resonite の「Slot 階層をそのまま Inventory に保存する」体験に、CAS と予算の境界を付けて近づけた形。モジュール文書は v2 の保証をまだ書いていない（保守性の文書ずれと同根）。
  > 対象ファイル: `assets-server/lib/assets/prefab/payload.ex`

### world-server（案内所・門番・監査）

- **ManifestSeal・短命 mTLS・HostAttestation・Ed25519 PoP・Room 鍵 epoch・canonical revision CAS・HostDelegation・handover 二段 CAS・kick 拒否リスト・音声通報 API・接続監査ログ ほか（継続）** `+86`
  > 前回値を据え置き。当日 world 450 tests（前回 437）, 0 failures（`hex.audit` を除く診断実行）。前回 3 件落ちていた音声ベクタテストも通過。
  > 対象ファイル: `world-server/lib/world/`, `world-server/lib/world_web/`

- **Save にコンポーネントを載せ、ヘッダと16進プロパティを検証したうえで、エンティティ単位の全置換として正本に書く（新規・S5 / S8）** `+2`
  > `normalize_component_records/1`（`scene.ex` L426-436）は形の合わないレコードを `:invalid_entry` で弾き、部分マージではなく「そのエンティティのコンポーネント一覧を丸ごと置き換える」意味論にした。部分更新を許すと Save 間で古いコンポーネントが残る、という CRDT と永続化の食い違いを入口で避けている。書き込みは既存の `SceneBudget.ensure_composed` / `encode_checked`（L1272-1273, L1326-1328）を通るので、件数・バイトの上限は従来どおり効く。
  > 対象ファイル: `world-server/lib/world/rooms/scene.ex`（L426-436, L1260-1330）

- **Save の duplicate は、複製元が既存の正本エントリに実在し、`blake3` と `half_extent` が一致することを確認してから永続化する（新規・S12）** `+2`
  > `apply_save_duplicates/3`（`scene.ex` L822 以降）は、複製の出所（`source_pool`）を Save 前の正本と同 Save の spawn に限り、出所のメッシュ参照と箱寸法を突き合わせる（L594 のコメントが「任意の blake3 を duplicate 経由で持ち込ませない」と目的を明記）。件数は `entries + duplicates ≤ SceneBudget.max_entries()`（L826）。Untrusted Host が「複製」と称して未承認アセットを正本に紛れ込ませる経路を、権限ではなくデータの出所で塞ぐ設計で、ホストを信用しない前提と整合する。
  > 対象ファイル: `world-server/lib/world/rooms/scene.ex`（L590-600, L822-880）

## 技術評価層 — 共通契約層

### protocol/（ワイヤ契約 SSoT）

- **PROTOCOL_PIN・Manifest / Frame / Input / Presence の責務分離・f64 空間量・キー式ヘルパ・decode 上限・音声ワイヤ（継続）** `+53`
  > 前回値を据え置き。当日 protocol 188 tests（lib 169 + 統合 19。前回 165）PASS、protoc スキーマコンパイル PASS。
  > 対象ファイル: `protocol/proto/`, `protocol/src/`

- **編集ワイヤを 12 種の op（Spawn / Despawn / Reparent / SetField / Save / Attach / Detach / SetComponentEnabled / Duplicate / CreateNode / RestoreFromTrash / SpawnPrefab）と多 op バッチへ拡張し、受信側の上限を同時に足した（新規・S5〜S17）** `+3`
  > `edit.proto` L29-47 の `oneof op` に番号を飛ばさず足し、提案は `repeated EditOp ops`（L21）で 1 署名・1 `op_id` の原子バッチにした。並行して `decode_limits.rs` に `SceneSnapshot` のノード・コンポーネント・プロパティ数・プロパティ長・`blake3` 長・`op_chain_hash` 長（32 バイト固定、短すぎも長すぎも拒否）、`visual_overrides`・`dual_ast_states` の上限を足し、`RenderFrame` と `SimState` の両方の decode 後検査から呼ぶ。ワイヤを広げる PR で受け手の DoS 上限を同時に入れる習慣が崩れていない。Zenoh / Bevy の生ワイヤより一段厳しい。
  > 対象ファイル: `protocol/proto/edit.proto`（L14-47）, `protocol/proto/render_frame.proto`（L34-102）, `protocol/src/decode_limits.rs`

- **EditCommit に畳み込み後の 32 バイト `op_chain_hash` を載せ、欠落時は `latest_op_chain_hash` 付きの増分 catchup で追いつく（新規・S16。前回提案の実装）** `+2`
  > `edit.proto` L237-238 で受理コミットごとに連鎖ハッシュの先端を載せ、catchup 応答（L251-259）は各コミットが自分の `host_sig` と `op_chain_hash` を持つ。クライアントは snapshot 全量に戻らず、連鎖の一致で差分適用の正しさを確かめられる。前回「通報時の証拠チェーンにする」と提案した土台がワイヤに入った（host 交代時の照合が本番で `None` なのは weaknesses 参照）。
  > 対象ファイル: `protocol/proto/edit.proto`（L230-260）, `client/shared-sim/src/scene_store/op_chain.rs`

### client/shared-sim・client/client-core（Pure Rust 共有核）

- **SceneStore（疎 CRDT）・SlotGraph・ManifestIndex・EntityKind・LBVH・EpochSheet 系（継続）** `+21`
  > 前回値を据え置き。当日 shared-sim 277 tests（前回 238）+ 2 ignored。
  > 対象ファイル: `client/shared-sim/src/`

- **Dual-AST Kernel を、tick 予算・Ring 1 / Ring 2 出力の型分離・コンポーネントごとの Ring 1 書き込みレート・fail-closed の汎用フィールド書き込みつきで実装した（新規・S15 / S20 / S28。前回の目標項目・提案の実装）** `+4`
  > `kernel.rs` L25-31 で `MAX_LOGIC_OPS_PER_TICK = 4096`・`MAX_LOGIC_EFFECTS_PER_TICK = 256`・`MAX_RING1_WRITES_PER_SEC_PER_COMPONENT = 4`・`MAX_STEP_DT_SEC = 0.25` を固定し、`step_split`（L241）は出力を `Ring1DiscreteEffect`（L35。永続・署名対象）と `VolatileRing2Effect`（L91。揮発・描画上書き）に型で分ける。60Hz の毎 tick 評価が Ring 1（CRDT / 永続）を汚さないことを「600 tick 回して Ring 1 効果 0 件・`mutation_rev` 不変」のテストで固定している。グラフはストアが変わったときだけ組み直す。S28 の `SetComponentFieldF32` は種別違い・Logic 自身への書き込み・整数フィールド ID を fail-closed で拒否し、循環はテキスト DSL の往復時に隔離、引き継ぎ状態の NaN は無害化する。
  > Resonite の ProtoFlux は同期値と局所値の区別をユーザーに委ねるが、ここでは Kernel の型が区別を強制する。個人プロジェクトの論理実行器として、予算・書き込み面・決定性の 3 点が最初から揃っているのは珍しい。
  > 対象ファイル: `client/shared-sim/src/dual_ast/kernel.rs`（L1-370）, `client/shared-sim/src/dual_ast/ast.rs`, `client/shared-sim/src/dual_ast/mod.rs`

- **SceneStore を第一級コンポーネント・単一レジストリ・COW・種別インデックス・親子逆引きインデックスへ拡張し、サブツリー複製のリマッパを純関数で持つ（新規・S1 / S11 / S16 / S17）** `+2`
  > コンポーネントの登録を 1 か所に集め（S1）、S17 でストアをコピーオンライトにして読み手（snapshot・描画抽出）が書き手を止めない土台を作った。`scene_store/duplicate.rs` の `remap_prop_value`（L164）は複製時に EntityRef / ComponentRef をサブツリー内へ付け替え、外部参照は残す。Unity の Prefab 複製で起きがちな「参照が元を指したまま」を型で避ける。
  > 対象ファイル: `client/shared-sim/src/scene_store/store.rs`, `client/shared-sim/src/scene_store/duplicate.rs`（L164-600）

- **描画・編集の純ロジックを `alchemy-client-core`（`#![forbid(unsafe_code)]`・OS / ネットワーク依存なし）に切り出し、wasm32 ビルドを CI のゲートにした（新規・S21 / S27）** `+2`
  > `client-core/src/lib.rs` L4, L12 で unsafe を禁止し、clock・lighting・material・pending_edits・transport（`SpaceTransport` trait）・undo_stack を収める。`rust-ci.yml` L172-192 の「Rust — wasm32 crates (ui/shared-sim/client-core)」ジョブが `wasm32-unknown-unknown` の release ビルドを毎 PR で確かめる。Web / Quest への展開目標に対して、「どこまでが移植可能か」を crate 境界と CI で示した。
  > 対象ファイル: `client/client-core/src/lib.rs`, `.github/workflows/rust-ci.yml`（L172-210）

## 技術評価層 — ホストユーザー端末

### client/host-server（Untrusted 計算ホスト）

- **XPBD / Epoch・SoftLease・Intent rate・Presence・Leave / TTL・credential worker・zenoh-publish 分離・LBVH 計測・host 署名 Frame（継続）** `+67`
  > 前回値を据え置き。当日 host-server lib 105 + bin 268 tests（前回 316）PASS。
  > 対象ファイル: `client/host-server/src/`

- **co-editor RBAC・保護ロック・サブツリー ACL を、1 回の台帳ロックの中で全 op 種別（バッチ含む）に対して評価し、循環は fail-closed にした（新規・S9 / S22）** `+3`
  > `edit.rs` L396-397 のとおり、Privileged でない編集者には `SCENE_FLAG_LOCKED` と `EDIT_SCOPE_OWNER_SUB` を同じ ledger ロック下で検査する。`subtree_acl_allows`（L480-496）は祖先を辿って有効な区画所有者を求め、循環や深さ超過は拒否側に倒す。co-editor は区画所有者フィールドそのものを書けず（L525, L555）、Save と保護ロックの切り替えは Privileged 限定（L585-586）。検査とコミットの間に台帳が変わる TOCTOU を、ロックの粒度で避けている。テスト（L4141-4175, L5164 付近）が「ロック済みエンティティ」「区画外」「自分で区画を書き換える」を否定系で固定する。
  > 対象ファイル: `client/host-server/src/edit.rs`（L340-600, L4140-4180, L5160-5210）, `client/host-server/src/session.rs`

- **Dual-AST をホストの物理 tick に結線し、Ring 1 の書き込みは host 署名つき EditCommit として台帳へ、Ring 2 の光・発光の上書きは有限性を確かめて `RenderFrame.visual_overrides` へ流す（新規・S15 / S24）** `+2`
  > `host_loop.rs` の `step_dual_ast`（L455-553）は Kernel の 2 系統出力をそのまま別経路へ配る。永続化される変化は人の編集と同じ `bump_tip_sign_and_log` を通るので、Logic による書き込みも `op_chain_hash` の連鎖と署名に乗る。台帳 Mutex の poison は `exit(78)` で止める。「スクリプトの書き込みは誰の権限か」を、host の署名という既存の信頼の根に揃えた。
  > 対象ファイル: `client/host-server/src/host_loop.rs`（L455-553）

- **PlannedHandoverBundle（SimState + RoomSnapshot + duplicate 出所 + Dual-AST 実行状態）を 1 単位で受け渡し、受け手は有限性と Dual-AST 状態の妥当性を検疫してから台帳へ戻す（新規・S20 / S24）** `+2`
  > `sim_state.rs` L471-580。出所は前ホストの公開鍵（`ALCHEMY_PREV_HOST_PUB`・`main.rs` L930）で検証し、検疫（L532-561）は非有限値と不正な Dual-AST 状態を拒否する。物理・シーン・論理の 3 状態を別々に引き継ぐと、交代の瞬間に食い違う。それを 1 バンドルに束ねた判断は正しい（本番で `op_chain_hash` 照合を渡していない点は weaknesses）。
  > 対象ファイル: `client/host-server/src/sim_state.rs`（L460-580）, `client/host-server/src/main.rs`（L700-720, L1449-1474）

- **物理 Grab と SoftLease の調停を 1 か所にまとめ、掴んでいる間は編集リースを持ち、離したら確定 Commit を 1 本出す（新規・S14）** `+1`
  > 物理の保持者と編集リースの保持者が別人になる状態を作らない。前回の Grab 解放 Commit（#565）を、Gizmo とバッチ編集にも同じ規則で広げた。
  > 対象ファイル: `client/host-server/src/edit.rs`, `client/host-server/src/live_edit.rs`

### client/app（体感・描画・UI エンドポイント）

- **Zenoh 受信門番・補間と手元予測・XR / Desktop 切替・Spatial Lens 初期実装・音声バスと通報 UI・HostSupervisor・OS vault（継続）** `+89`
  > 前回値を据え置き。当日 app 995 tests（前回 765。うち 6 件は Windows 全件実行でのみ失敗。weaknesses 参照）。
  > 対象ファイル: `client/app/src/`

- **共同編集の Undo / Redo を、32 バイトのハッシュ前提条件（CAS）つきの記録で実装し、構造操作（Reparent・Attach / Detach・Despawn → ゴミ箱復元・Duplicate・CreateNode）まで逆操作を持つ（新規・S9 / S13）** `+3`
  > `client-core/src/undo_stack.rs`（1,251 行）の各記録は `before_hash` / `after_hash`（L59-71, L86-87, L138-139）を持ち、Undo は「いまの値が自分の書いた後の値と一致するとき」だけ逆操作を出す（`expected_hash`・L158, L598）。他人が上書きした値を Undo で巻き戻さない、共同編集で最も事故の多い点を正しく扱っている。深さは 64 で打ち切る。Google Docs 系の選択的 Undo と同じ考え方を、空間エディタの構造操作まで広げた例は OSS でも少ない。小さな傷として、純ロジックの crate にプロセス全域の `static UNDO_COMP_ID_SEQ`（L40）が残る。
  > 対象ファイル: `client/client-core/src/undo_stack.rs`

- **PBS（Cook-Torrance GGX + Lambert）・Toon（影ぼかし・リム・アウトライン）・ACES トーンマップを入れ、マテリアル uniform を `#[repr(C)]` 契約と入力の無害化で固め、パラメータ更新は `write_buffer` だけで PSO を作り直さない（新規・R0〜R1 / S18）** `+3`
  > `shader.wgsl` L224-325 に GGX 分布・Schlick-GGX / Smith 幾何項・Schlick Fresnel・Narkowicz ACES を実装。`material.rs` L1-16 の保証どおり、`MaterialPbsUniform`（48 バイト）と `MaterialToonUniform`（112 バイト）は 16 バイト境界の倍数で WGSL と一致し、`sanitized()` が非有限・範囲外を丸める（roughness ≥ 0.04、emissive 上限。テスト L520-522）。S18 でエンティティごとのマテリアルを動的オフセット表に載せ、世代が変わらなければ書き込みを省く。Bevy の StandardMaterial と同等の基本形を、VRChat 系の Toon 表現と並べて持てるようにした。
  > 対象ファイル: `client/app/src/shader.wgsl`（L220-420）, `client/app/src/shader_toon.wgsl`, `client/app/src/material.rs`

- **描画スロット 16 の上限を撤去し、デバイス上限から容量を決める単一の動的オフセット uniform プールにした（新規・S23）** `+2`
  > `scene/gpu.rs` L1437-1545 の `DrawUniformStaging` は GPU 無しでテストできる純 CPU の詰め込み器で、ストライドは `min_uniform_buffer_offset_alignment`（256 以上）に揃え、上限は `max_buffer_size / stride` と `MAX_DRAW_UNIFORM_CAPACITY`（65,536）の小さい方。`DrawUniformPool` はバッファとバインドグループを 1 つだけ持ち、パスごとに使い回す。前回まで「16 体を超えたメッシュは描かれない」が保証表の非保証にあった問題を、wgpu の定石で解いた。
  > 対象ファイル: `client/app/src/scene/gpu.rs`（L1423-1560）, `client/app/src/scene/mod.rs`（L59）

- **3D Gizmo と OpenXR 両手操作を、GPU もネットワークも持たない純粋な幾何コアとして Desktop / XR で共有した（新規・S14）** `+2`
  > `gizmo.rs` L1-14 の保証表のとおり、距離スケールの 3 軸レイ判定（移動・回転・拡縮）、World / Local 切替と決定的スナップ、複数選択のバッチ（`MAX_EDIT_BATCH_OPS` まで）、両手の一様拡縮・回転・中点移動を 1 モジュールに収め、描画・署名・権限は別モジュールと明記する。Unity / Godot のエディタ Gizmo と同じ分離で、VR の両手操作まで同じ核で扱う。
  > 対象ファイル: `client/app/src/gizmo.rs`

- **Spatial Lens を Inspector / Hierarchy / ノード CRUD / 参照バインド（レーザーで EntityRef / ComponentRef を指す）/ CJK 入力まで広げ、値は Epoch・SceneStore・保留編集の 3 層から解決する（新規・S2〜S3 / S13 / S15 / S22）** `+2`
  > 値を「確定（SceneStore）」「下書き（PendingEditOverlay）」「表示（Epoch）」の 3 層で解決し、RoomSnapshot 受信時に保留編集と突き合わせて収束させる（S2）。Resonite の Inspector に近い体験を、UIX をスロットとして持たない方針（`spatial_lens/mod.rs` L1）のまま実現した。
  > 対象ファイル: `client/app/src/spatial_lens/`, `client/client-core/src/pending_edits.rs`

- **Late Join を RoomSnapshot で疎 SceneStore ごと収束させ、snapshot 自体を host 署名と Room AEAD で守る（新規・S2 / S8 / S12）** `+1`
  > 応答は `sign_frame` と `room_aead::seal_shared(AeadKind::Snapshot)`（`main.rs` L530-537）を通り、資格の hard expiry 後は `reply_err` で止まる（L503-512）。途中参加者が Manifest だけでなく編集済みのコンポーネント状態まで受け取れる（構築コストの問題は weaknesses）。
  > 対象ファイル: `client/host-server/src/main.rs`（L500-545）, `client/app/src/bus/frame/mod.rs`（L350-370）

## 技術評価層 — 転送・公開エッジ

### relay-server / edge / relay-agent

- **zenohd の role CN ACL、Allocation Token → 短命 mTLS、音声キー族の対称 ACL、Cloudflare Tunnel 運用（継続）** `+27`
  > 前回値を据え置き。期間中の変更は OpenSSL 版ゲート（前回減点の修正のため加点しない）のみ。当日 relay-agent 46 tests PASS。
  > 対象ファイル: `relay-server/`, `relay-agent/`, `edge/`

## 横断評価

### テスト戦略

- **ピラミッド形状、hermetic Docker CI、cargo-fuzz、WAN 音声 E2E、否定系テストの厚み（継続）** `+43`
  > 前回値を据え置き。
  > 対象ファイル: `.scripts/ci.sh`, `.github/workflows/`

- **音声の Compose E2E を、Relay 切断・鍵 epoch 回転・ToS 版切替のシナリオと、30 人 / 同時発話 5 の負荷・遅延記録ハーネスまで広げた（新規・x0154 Phase 2a〜2c）** `+3`
  > Phase 2a で音声バスを lib 化して E2E プローブが本番と同じ `voice-bus` を通すようにし、2b で切断後の自動再送なし・旧 epoch AEAD の破棄・再同意待ちでの空ボディ通報を検証した。2c の `voice-load-e2e.yml` は記録専用（閾値ゲートなし）と明記したうえで遅延分布を残す。合成音声の VoIP 基盤でここまでの E2E を持つ個人 OSS は少ない。
  > 対象ファイル: `.github/workflows/voice-load-e2e.yml`, `.github/workflows/e2e-compose.yml`, `client/voice-e2e-probe/`

- **Rust のテストが約 1,712 → 約 2,076 件に増え、Dual-AST の「600 tick で Ring 1 効果 0」、Undo の CAS 前提、権限の否定系、decode 上限、handover 往復を各層で固定した（新規）** `+2`
  > app 995・host-server 373・shared-sim 279（ignored 2 含む）・client-core 7・音声系 4 crate 325 ほか。world 437 → 450、assets 251 → 261、protocol 165 → 188。増えた分の多くが「拒否する側」のテストで、機能追加の速度に対してテストが痩せていない。
  > 対象ファイル: `client/`, `world-server/test/`, `assets-server/test/`, `protocol/`

- **wasm32 ビルドを PR ゲートにし、移植可能な crate の境界を CI で固定した（新規・S21）** `+1`
  > `rust-ci.yml` L172-210。rlib サイズもログに出す。
  > 対象ファイル: `.github/workflows/rust-ci.yml`

### 可観測性

- **localhost 限定 `/metrics`、tick lateness・JWKS 鮮度・写しコストの別カウンタ、構造化イベント名、Dispatcher 滞留メトリクス（継続）** `+13`
  > 前回値を据え置き。CAS 読取障害の別メトリクスは前回減点（W10）の修正なので加点しない。
  > 対象ファイル: `client/host-server/src/metrics.rs`, `assets-server/lib/assets/`, `world-server/lib/world/`

### エラーハンドリング

- **fail-closed の徹底、ロック poison の明示終了、CAS 競合の再試行境界、通報の非同期再送（継続）** `+9`
  > 前回値を据え置き。
  > 対象ファイル: `client/`, `world-server/lib/world/`

### 変更容易性・保守性

- **保証 / 非保証のモジュール文書、層別 crate 分割、マジックナンバーの定数化、TODO / FIXME 0 件（継続）** `+14`
  > 前回値を据え置き。`system_ui/mod.rs` の分割と client-core の切り出しは、前者が前回減点の修正、後者は client/shared-sim 側で加点したため、ここでは加点しない。
  > 対象ファイル: `client/`, `world-server/`

### 開発者体験（DX）

- **`ci.sh` の単一エントリ、hermetic Docker 名前付きボリューム、前提ツール表（継続）** `+10`
  > 前回値を据え置き。
  > 対象ファイル: `.scripts/ci.sh`, `README.md`

### セキュリティ・配布可能性

- **3 層の署名（auth JWT / Room Token / host 署名）、Room AEAD、`cargo deny`・`hex.audit` の CI ゲート、OS vault、Windows リリース（継続）** `+18`
  > 前回値を据え置き。当日 `cargo deny` advisories OK。Custom 接続の TLS 既定化は前回減点の修正なので加点しない。編集の RBAC / ACL は host-server で加点した。
  > 対象ファイル: `client/deny.toml`, `.github/workflows/`, `client/app/src/operator_prefs.rs`

### プロジェクト全体設計

- **保証の原則の一貫適用、ライセンス 4 階層の遵守、改善計画と再判定の運用、PR 経由の出荷（継続）** `+27`
  > 前回値を据え置き。期間中の 45 本の PR（#590〜#634）はすべて PR 経由でマージされ、前回指摘 12 件は P1 / P2 系の PR で対応された。一方、S 系列の設計が `architecture/` に反映されていない点は weaknesses -3 とした。
  > 対象ファイル: `.workspace/0_doc/architecture/`, `.workspace/roadmap/`, `LICENSE`
