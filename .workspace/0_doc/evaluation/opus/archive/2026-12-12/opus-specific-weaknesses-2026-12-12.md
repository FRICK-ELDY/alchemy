# Alchemy — マイナス点詳細（第1評価者 Claude Opus 5.5 / 2026-12-12）

> 評価対象コミット: `main` `460f83b`（#634 マージ直後）。前回（自系統）`85d06e2` から 243 コミット、PR は #590〜#634（R0〜R1 の描画、S1〜S28 の共同創作基盤、x0154 Phase 2a〜2c の音声 E2E、前回指摘の修正 P1/P2 系）。
> 判定はすべて当日のコード再読とローカル実行に基づく。第2評価者（`gpt/`）の文書は参照していない。
> 前回マイナス（自系統 6 件・-7、まとめ W1〜W12・-15）の再判定は末尾の「前回指摘の再判定」節にまとめた。

## 採点基準

| 点数 | 基準 |
|:---:|:---|
| -1 | 改善余地あり。動作はするが設計・品質上の軽微な問題 |
| -2 | 重要な機能・設計の欠如。放置すると将来の拡張を阻害する |
| -3 | 設計上の明確な欠陥。バグ・クラッシュ・性能劣化を引き起こしうる |
| -4 | プロジェクトの価値命題を損なう重大な欠如。説明責任が果たせない |
| -5 | プロジェクトの根幹を揺るがす致命的な欠陥。存在しないに等しい |

| 観点 | 当日 | 前回 |
|:---|---:|---:|
| world-server | -2 | 0 |
| client/host-server | -3 | 0 |
| client/app | -2 | -3 |
| テスト戦略 | -1 | -1 |
| 変更容易性・保守性 | -2 | -1 |
| 開発者体験（DX） | 0 | -1 |
| プロジェクト全体設計 | -3 | -1 |
| **合計** | **-13** | **-7** |

---

## 技術評価層 — 運営側コア

### auth-server

（当日マイナスなし。`mix hex.audit` の `decimal` / `hpax` アドバイザリは横断「セキュリティ・配布可能性」に記録のみ。）

### assets-server

（当日マイナスなし。）

### world-server

- **S25 の「破壊的 Save 拒否」は件数しきい値の場当たり規則で、回避は容易・正当な全削除は拒否し、波及検証の正規フック（`World.Verifier.verify_ripple/3`）を通らず、保証表にも載っていない（新規）** `-2`
  > `ensure_non_destructive_save/4`（`scene.ex` L338-347）は「Save 前に user_root 以外が 2 件以上あり、Save 後に 0 件、かつ spawn も duplicate も無い」ときだけ `:destructive_save_rejected` を返す。逆に言えば、改ざんしたホストは 1 件だけ残すか、ダミーを 1 件 spawn すれば同じ破壊を通せる。一方で、所有者が意図して部屋を空にする操作は拒否される。守りたい性質（「Untrusted Host がワールドの永続状態を一括で壊せない」）に対して、規則が性質を表していない。
  > さらに配置が境界規則とずれている。`license-and-boundaries.mdc` は波及操作の拡張点を `verify_ripple/3`（`World.Verifier` → `RippleEngine`、既定 `NoopRippleEngine`）と定めているが、`verifier.ex` L11 のとおり本番の呼び出し元は今も 0 件で、S25 の規則は `scene.ex` に直書きされた。「OSS 側にしきい値ヒューリスティックを置かない」方針とも緊張関係にある（今回の規則自体は独自アルゴリズムではないが、しきい値を増やしていく足場になる）。`architecture/` 全体で "destructive" は 0 件で、`world-server.md` / `trust-boundary.md` に行が無い。
  > 改善方針: (1) Save の破壊防止を「件数」ではなく「権限」で表す。owner 以外（co-editor・委任ホスト）の Save は despawn 件数に上限を置くか、canonical 実体の despawn を owner 署名の明示操作に限る。(2) 判定は `World.Verifier.verify_ripple(room_id, :save, ctx)` を経由させ、既定 Engine に今の最小規則を移す。(3) `world-server.md` の保証表に「Save で拒否するもの／しないもの」を書く。
  > 対象ファイル: `world-server/lib/world/rooms/scene.ex`（L334-351）, `world-server/lib/world/verifier.ex`（L11-21）, `.workspace/0_doc/architecture/world-server.md`

## 技術評価層 — ホストユーザー端末

### client/host-server

- **snapshot queryable が、問い合わせのたびに `live_edit` ロックを取って SceneStore 全量を組み立て・署名・AEAD 封緘し、キャッシュもレート制限も無い（新規）** `-2`
  > S8 / S12 で snapshot 応答に疎な SceneStore（ノード・コンポーネント・プロパティ）と `duplicate_origins` が載った（`main.rs` L522-529）。応答は `led.room_snapshot()`（`live_edit.rs` L867-874 → `RoomSnapshot::from_scene_store`）でストア全体を毎回走査し、その間 `live_edit` の Mutex を握る。同じ Mutex は物理 tick 内の Dual-AST ステップ（`host_loop.rs` の `step_dual_ast`）と SimPatch の排出でも毎 tick 取られる。
  > クライアントは入室時だけでなく、Interest セル進入（`bus/frame/mod.rs` L830, L1107）と EditCommit の欠落検知（`bus/edit.rs` L195, L246, L364）でも snapshot を取りに来る。参加者が動き回る部屋では、host は 1 問い合わせごとに最大 4,096 ノード × 8 コンポーネント × 64 プロパティ規模の構築を物理と同じロック下で繰り返す。小さな問い合わせから大きな応答を作る増幅点でもあり、ゲストが連打した場合の抑制は無い（`snapshot` に関するレート制限・予算の実装は 0 件）。`decode_limits.rs` の上限は受け手の防御で、送り手のコストは抑えない。
  > 改善方針: `scene_rev`（または `op_chain_hash`）をキーに「封緘済み snapshot」を 1 つだけキャッシュし、tip が進んだときだけ作り直す。構築はロック外のコピーオンライト版（S17 で SceneStore は COW 化済み）から行う。`session_pub` ごとの軽いトークンバケットを置き、Interest 進入は差分（edit_log catchup）を優先して全量は最後の手段にする。
  > 対象ファイル: `client/host-server/src/main.rs`（L500-545）, `client/host-server/src/live_edit.rs`（L867-874）, `client/app/src/bus/frame/mod.rs`（L350-367, L830, L1107）

- **計画交代・クラッシュ昇格の「検疫」は、本番では `op_chain_hash` 照合を渡さず（`None`）、複数候補から選ぶ関数は未配線のまま。計画交代でバンドルが解けなければ黙って復元を省く（新規）** `-1`
  > `apply_planned_handover_bundle(bundle, None, …)`（`main.rs` L1460-1462）と `apply_crash_scene_promotion(&candidate, None, …)`（L1485-1487）は、どちらも期待 `op_chain_hash` に `None` を渡す。`quarantine_planned_handover_bundle`（`sim_state.rs` L532-561）の連鎖照合が働くのはテスト（L858, L871）だけになる。計画交代の出所は前ホストの公開鍵（`ALCHEMY_PREV_HOST_PUB`）で署名検証されるので即座の穴ではないが、S25 が「CrashPromote の SceneStore 検疫昇格」と名乗る中身は有限性・Dual-AST 状態の妥当性検査に留まる。
  > `select_best_crash_scene_candidate`（L624-625）は `#[cfg_attr(not(test), allow(dead_code))]` で本番から呼ばれない。生存クライアント 1 人の snapshot をそのまま昇格させる。加えて Planned モードで `from_sim_state_wire` が `None` を返すと（L1452-1474）、エラーにせず Dual-AST 状態と台帳の復元を省いて起動を続ける。コメントは "fail-closed" と書くが、この分岐だけは fail-open。
  > 改善方針: 交代時は world の canonical `scene_rev` と最後に world が受理した `op_chain_hash`（S16 で EditCommit に載った）を期待値として渡す。CrashPromote は複数の生存クライアントから候補を集めて `select_best_crash_scene_candidate` を通す。Planned でバンドルが解けない場合は起動を止めるか、Cold へ明示的に降格してログと metrics に残す。
  > 対象ファイル: `client/host-server/src/main.rs`（L1449-1494）, `client/host-server/src/sim_state.rs`（L532-580, L624-660）

### client/app

- **`system_ui/mod.rs` は解体できたが、肥大は別のファイルへ移った。S27「モノリス解体」の後も 3,000 行超の本番コードが 6 ファイル残る（前回 -1 を superseded・再採点）** `-2`
  > 前回の対象 `system_ui/mod.rs` は 6,645 → 337 行になり、その点は解決した。ただし同じ期間に、テストモジュールより前の本番コードだけで `surface/desktop/mod.rs` 約 3,595 行（ファイル全体 2,808 → 3,939 行）、`surface/xr/core.rs` 約 2,700 行（全体 1,507 → 4,104 行）、`spatial_lens/extract/mod.rs` 3,374 行、`scene/mod.rs` 3,067 行、`surface/desktop/session_flow.rs` 2,811 行、`system_ui/dash/state.rs` 2,340 行（前回 2,053）。host 側も `edit.rs` 1,701 → 5,215 行、`sim/mod.rs` 3,816 行、`live_edit.rs` 3,514 行になった。
  > S27（#632）は「extract.rs / scene.rs モノリス解体」と称したが、実態は `extract.rs` → `extract/mod.rs` の改名に近く、行数はほぼ変わっていない。Desktop と XR の surface は Gizmo・Spatial Lens・両手操作の結線を受けて、前回の 1.4〜2.7 倍に膨らんだ。分割の判断基準（保証の単位で分ける）が、機能追加の速度に追いついていない。
  > 改善方針: surface は「入力の正規化」「ツール状態（Gizmo / Lens / ラジアル）」「描画パス組み立て」の 3 つに分け、Desktop / XR 共通のツール状態は `client-core` か専用 crate へ寄せる。`extract/mod.rs` は Hierarchy / Inspector / 参照バインドごとに分ける。CI に「本番コード 2,000 行超のファイル一覧」を出力するだけのステップを置き、増加を PR 上で見えるようにする。
  > 対象ファイル: `client/app/src/surface/desktop/mod.rs`, `client/app/src/surface/xr/core.rs`, `client/app/src/spatial_lens/extract/mod.rs`, `client/app/src/scene/mod.rs`, `client/app/src/surface/desktop/session_flow.rs`, `client/host-server/src/edit.rs`

## 横断評価

### テスト戦略

- **`operator_prefs` の epoch テストが、プロセス全域の `AtomicU64` を共有するため Windows の全件実行で毎回落ち、後続 5 件が Mutex の poison で連鎖失敗する（新規）** `-1`
  > `REMEMBER_CLEAR_EPOCH`（`operator_prefs.rs` L38）はプロセス全域の静的カウンタで、`clear_remember_me_fields`（L747-755）が vault キーか平文 refresh を持つ prefs を消すたびに進む。テストは `PREFS_ENV_LOCK`（L964）で互いを直列化するが、同じ関数を呼ぶ別経路（`surface/desktop/session_flow.rs` L416, L426 など）はこのロックを取らない。`clear_without_remember_me_does_not_bump_epoch`（L1541）は「前後で epoch が 1 しか進まない」ことを assert するため、並行テストが epoch を進めると `left: 2, right: 1` で落ちる。落ちたテストはロックを握ったまま panic するので、`.lock().unwrap()` で同じロックを取る後続 5 件が `PoisonError` で連鎖失敗する。
  > 当日の Windows ローカル実行では `cargo test --workspace` 全件で 2 回中 2 回再現し（app 989 passed / 6 failed）、単独実行では通る。GitHub Actions（Ubuntu）の Rust CI は緑なので、CI とローカルの結果が割れる。「ローカル CI がエラーゼロで通過する」前提を満たしていない。
  > 改善方針: epoch をグローバルではなく `RememberClearEpoch` 型として prefs のハンドル（またはテスト用の注入点）に持たせ、テストは自前のインスタンスを使う。最低限、テストのロックを `lock().unwrap_or_else(|e| e.into_inner())` にして poison の連鎖を止め、assert を「自分の操作の前後差分」ではなく「自分のインスタンスの値」にする。
  > 対象ファイル: `client/app/src/operator_prefs.rs`（L38-50, L747-755, L964, L1541-1556）, `client/app/src/surface/desktop/session_flow.rs`（L416, L426）

### 可観測性

（当日マイナスなし。）

### エラーハンドリング

（当日マイナスなし。Planned でバンドルが解けない場合の fail-open は host-server の項に含めた。）

### 変更容易性・保守性

- **Sheet → Arena の毎 tick 写しは残ったまま、S26 で SimPatch による 2 本目の SimArena 書き込み経路が加わった。`live_edit.rs` のモジュール文書は「SimPatch は積まない」と書いたまま（前回 -1 を open・据え置き）** `-1`
  > `sim/epoch.rs` L1325-1349 の `sync_dirty_sheet_to_arena_work` は既定 tick で今も動く。そこへ S26（#631）が `apply_sim_patches`（L704 付近）を足し、SceneStore → SimPatch → SimArena の経路が Sheet 同期の後に走る。前回「状態表現 4 系統の並走」と書いた構造は、引退条件と期日（`scene_store_sim_arena.md` §9）を残したまま、書き込み経路が 1 本増えた。
  > `live_edit.rs` の冒頭文書（L34-43）は「SimPatch を積まない」「Arena への SimPatch 排出は未結線」「Undo の Intent 経路は未結線」を非保証に挙げるが、S26 で `drain_sim_patches`（L178）が結線され、Undo は S9 / S13 で実装済み。保証の単位で読むべき文書が、最も変更の多いファイルで最も古い。
  > 改善方針: 「Sheet 同期 → SimPatch 適用」の順序と、同じ列に両方が書いたときの勝ち負けを 1 か所（`sim/epoch.rs` の関数文書か `scene_store_sim_arena.md`）に表で書き、テストで固定する。`live_edit.rs` の文書を S26 時点に合わせる。
  > 対象ファイル: `client/host-server/src/sim/epoch.rs`（L700-720, L1325-1349）, `client/host-server/src/live_edit.rs`（L34-43, L178）

- **client 配下の `allow(dead_code)` が 60 → 120 件に倍増し、「S7 で Inspector から結線」「R1-4 で消費」など、既に過ぎたスライスを指す古い理由付きのものが多い。モジュール文書の非保証も追随していない（新規）** `-1`
  > `client/` 配下の `allow(dead_code)`（`cfg_attr(…, allow(dead_code))` を含む）は前回コミット `85d06e2` で 60 件、当日 120 件（うち `client/app` が 95 件）。理由コメントは「後続スライスで結線」の形が多いが、指しているスライスは既にマージ済みで、結線されたのか不要になったのかが読めない。TODO / FIXME は 0 件なので、未結線の負債は `allow(dead_code)` の注記だけで管理されていることになる。
  > モジュール文書も同様で、`material.rs` L14-16 は CRDT 永続化を「後続（R1-4）」とするが R1-4 は #596 でマージ済み、`spatial_lens/mod.rs` L14 は「Grab 解放の Commit」を非保証とするが #565 で実装済み、`scene/mod.rs` L18 は描画スロット上限を非保証に挙げるが S23 で 65,536 まで動的化された。
  > 改善方針: `allow(dead_code)` に期限付きの理由（スライス ID と「未結線 / テスト専用 / 公開 API」）を必須にし、CI で件数を出力する。スライス完了時のチェックリストに「触ったモジュールの保証 / 非保証の更新」を入れる。
  > 対象ファイル: `client/`（`allow(dead_code)` 120 件）, `client/app/src/material.rs`, `client/app/src/spatial_lens/mod.rs`, `client/app/src/scene/mod.rs`

### 開発者体験（DX）

（当日マイナスなし。前回の前提ツール記載の指摘は closed。）

### セキュリティ・配布可能性

（当日マイナスなし。`mix hex.audit` が `decimal 3.2.0`（EEF-CVE-2026-137152・MEDIUM）と `hpax 1.1.0`（MEDIUM 3 件）で exit 1 になり、auth / world / assets のローカル CI と `main` の World Server CI（#630 マージ後 2026-12-11T21:31Z から）が赤い。3 サービスとも `Decimal` を直接使っておらず、`hpax` は Bandit / Mint 経由の HTTP/2 ヘッダ圧縮。公開は 12-11 で、プロジェクトは過去 3 回（ash 3.39.2 / 3.40.0 / phoenix 系）を数日以内に更新している。依存更新は guardrails 上「人に回す」対象のため減点しない。提案側に記録した。）

### プロジェクト全体設計

- **S1〜S28 の 40 本超の PR が、`architecture/` の保証表・信頼境界表・現行コード地図を 1 行も更新していない。前回 P2-9 で自ら定めた「スライス完了条件に `current/` の更新」を、定めた直後に破っている（新規）** `-3`
  > `git log` で確認すると、S1（#601）から S28（#633）の期間に `.workspace/0_doc/architecture/` を触ったコミットは 0 件で、最後の更新は #565（b8793e6）。その間に入ったワイヤ・権限・永続化の変更は次のとおりで、どれも保証表に載っていない。
  > - 編集 op の追加: Duplicate / CreateNode / AttachComponent / DetachComponent / RestoreFromTrash / SpawnPrefab / Batch、component 単位 SetField（`protocol/proto/edit.proto`）
  > - 権限: co-editor RBAC・保護ロック `SCENE_FLAG_LOCKED`・サブツリー ACL `EDIT_SCOPE_OWNER_SUB`・Save の privileged 限定（`host-server/src/edit.rs` L396-600）
  > - 伝送: snapshot への疎 SceneStore 同梱、EditCommit の `op_chain_hash` と増分 catchup、`RenderFrame.visual_overrides`、PlannedHandoverBundle
  > - 永続化: Save でのコンポーネント全置換・duplicate の出所検査・破壊的 Save 拒否（`world-server/lib/world/rooms/scene.ex`）
  > 逆に、古い記述が現行の保証表に残っている。`client.md` L47 の非保証に「Dual-AST Kernel」、L49 の非保証に「任意 guest 編集 ACL」「editor_subs UI」と Room の「Save/Users/Permissions 本体は後続」、L31 に「最大 `MESH_DRAW_SLOTS`（=16）」（S23 で撤去）。`trust-boundary.md` はセキュリティの正本だが、新しい op と権限ゲートの行が無い。S の設計は `roadmap/` の計画メモ（`co-creation-*.md`・`inspector-scene-store-sim-arena.md` 等）にしか無く、「何を保証して何を保証しないか」を外から確かめる手段が無い。
  > 前回の -1（音声帯が `current/` に無い）は P2-9 で閉じ、`roadmap/README.md` L45 に「スライス完了条件に `current/` の更新」が入った。その規則が直後の 28 スライスで一度も守られていない点を重く見て -3 とした。この規模の権限面の変更が信頼境界表に無いと、外部レビューや監査で説明できない。
  > 改善方針: (1) `trust-boundary.md` に「編集 op × 誰が出せるか × どこで検証するか（host / world）× 失敗時の挙動」の表を足す。(2) `client.md` / `world-server.md` / `protocol.md` の保証表を S28 時点に合わせ、撤去済みの制約を消す。(3) `current/` の 02・06・07・09 に S 系列を入れる。(4) PR テンプレートに「`architecture/` 更新 or 不要の理由」欄を置き、`code-review.mdc` のチェック項目にする。
  > 対象ファイル: `.workspace/0_doc/architecture/trust-boundary.md`, `.workspace/0_doc/architecture/client.md`（L31, L47, L49）, `.workspace/0_doc/architecture/world-server.md`, `.workspace/0_doc/architecture/protocol.md`, `.workspace/0_doc/architecture/current/`, `.workspace/roadmap/README.md`（L45）

---

## 前回指摘の再判定（ルール A：コード側の回帰）

### 自系統 2026-12-07 のマイナス（6 件・-7）

| # | 前回の指摘（点） | 判定 | 根拠（当日再読） |
|:---:|:---|:---:|:---|
| 1 | Custom 接続がループバック以外でも平文 `http://` / `tcp/` に展開（-2） | **closed** | `operator_prefs.rs` `expand_custom`（L282 付近）がスキーム無しを既定で `https://` / `tls/` に展開し、平文は `host_is_loopback_or_lan`（L212 付近。RFC1918・リンクローカル・`fe80::/10`・`fc00::/7`）に限る。`endpoint_is_cleartext_remote`（L367 付近）は許可リスト方式で、Dash の確認ゲート（`system_ui/dash/state.rs`）と `tests/step1.rs` が使う。否定系テスト多数（L983-1290）。`trust-boundary.md` L76 に転送経路の行。保存済み Custom プロファイルの確認なし自動復元は非保証として明記 |
| 2 | `system_ui/mod.rs` が 6,645 行に膨張（-1） | **superseded** | `system_ui/mod.rs` は 337 行（click/・pull.rs・tests/ に分割）で当該ファイルは解決。肥大は surface / extract / scene / host edit へ移り、上記 client/app -2 に吸収 |
| 3 | world の音声ベクタテストがコンテナ外パスを読みローカル CI で FAIL（-1） | **closed** | `world-server/docker-compose.yml` L38 で `../protocol/testdata:/protocol/testdata:ro`、`ci.sh` が `ALCHEMY_PROTOCOL_TESTDATA` を渡し、`test/support/protocol_testdata.ex` が解決。当日 world 450 tests, 0 failures |
| 4 | 前提ツールの記載が cmake / OpenSSL 3.4+ に未追随（-1） | **closed** | README の前提表・`wsl-setup.sh`・`relay-agent/README.md` に cmake・`libasound2-dev`・OpenSSL 3.4+。`relay-agent/src/openssl_version.rs`（474 行）の `ensure_supported` を `run()`（`lib.rs` L313）で呼び、版不足を明示エラーで止める。当日 relay-agent 46 tests PASS（Git 同梱 OpenSSL 3.5.9） |
| 5 | `current/` が音声帯を載せていない（-1） | **closed（音声帯）→ 新規 -3 に後継** | P2-9 で `current/` 02・06・07・09 と `flows/voice-safety.md` に音声帯。スライス完了条件も追加。ただし S1〜S28 で同じ規則が守られておらず、全体設計 -3 を新規計上 |
| 6 | 状態表現の並走・Sheet → Arena 写し（-1） | **open（-1 据え置き）** | 写しは残り、S26 で SimPatch 経路が加わった。上記保守性 -1 |

**集計（自系統 6 件）: closed 3 / closed→後継 1 / superseded 1 / open 1**

### まとめ 2026-12-07 のマイナス（W1〜W12・-15）

| # | 項目（採用点） | 判定 | 根拠（当日再読） |
|:---:|:---|:---:|:---|
| W1 | Custom 接続の平文既定（-2） | **closed** | 自系統 #1 と同じ |
| W2 | 通報証拠の削除再試行（-2） | **closed** | `voice_reports.ex` に `voice_report_clip_tombstones`（revision CAS 付き）を導入し、purge の `sweep_tombstones` が削除成功まで再試行する。マイグレーション `20261207020000_voice_report_clip_tombstones.exs` |
| W3 | OpenSSL 3.4+ の実行時互換（-2） | **closed** | 自系統 #4 と同じ。起動時に版を検査して fail-closed |
| W4 | 固定 Ash の `hex.audit` 赤（-1） | **closed** | auth / world の lock で ash 3.40.1。ただし当日は別の `decimal` / `hpax` アドバイザリで再び赤（減点せず・提案に記録） |
| W5 | world 音声 fixture のローカル CI 失敗（-1） | **closed** | 自系統 #3 と同じ |
| W6 | `system_ui/mod.rs` と Dash 状態の集中（-1） | **superseded** | 自系統 #2 と同じ。client/app -2 に吸収 |
| W7 | 状態表現の並走（-1） | **open** | 自系統 #6 と同じ |
| W8 | 現行地図に音声帯が無い（-1） | **closed** | 自系統 #5 と同じ |
| W9 | 保証表の非保証が実装済み経路を指す（-1） | **partial → superseded** | `client.md` の補間・通報 UI・WAN 音声シナリオは保証側へ移った。一方で S1〜S28 の実装が非保証に残る（Dual-AST Kernel・編集 ACL・描画スロット上限）。全体設計 -3 に吸収 |
| W10 | ローカル CAS の読取障害が欠損と区別できない（-1） | **closed** | `assets/blobs.ex` が読取失敗を `:storage_unavailable` に分け、503 + `Retry-After` を返し、別メトリクスで数える。当日 assets 261 tests, 0 failures |
| W11 | オーバーレイ脱スポーン後の収束経路（-1） | **closed** | `host_loop.rs` の `apply_overlay_resync` と `inventory_despawn.rs` の `plan_overlay_resync` が、Reject 後に正本を再取得して世代ガード付きで再投影する。テストあり |
| W12 | 前提ツールの記載（-1） | **closed** | 自系統 #4 と同じ |

**集計（まとめ 12 件）: closed 9 / open 1 / superseded 2（うち W9 は partial を経て吸収）**
