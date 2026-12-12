# Alchemy — 改善計画（2026-12-07）

- **根拠**: [まとめ 2026-12-07](evaluation-2026-12-07.md) · [マイナス点の統合一覧](specific-weaknesses-2026-12-07.md)
- **方針**: 門番・署名・検証・品質ゲートは緩めない。依存の追加・更新と、認可・暗号に関わる更新は人に回す（[guardrails.mdc](../../../.cursor/rules/guardrails.mdc)）。テストは消さず、直す。

---

## 優先度の考え方

| 優先 | 基準 |
|:---:|:---|
| **P0** | 資格情報・秘密・証拠の経路が弱い。すぐ塞ぐ |
| **P1** | 品質ゲートや CI が赤のまま。または運用で詰まる |
| **P2** | 設計の集中・文書の追随。次の拡張の前に片付ける |

---

## P0 — 資格情報・証拠の経路

### 1. Custom 接続の平文既定をやめる（W1 · -2）

- **現状**: `expand_custom`（`client/app/src/operator_prefs.rs` L159-229）が、スキーム無しの入力を無条件に `http://` / `tcp/` に展開する。ログイン・`/tokens`・音声通報が平文で飛ぶ。
- **対応**:
  1. 非ループバック・非 RFC1918 のスキーム無し入力は `https://` に展開する。
  2. ループバック（`127.0.0.0/8`・`::1`・`localhost`）と LAN（RFC1918・リンクローカル）だけ http 既定を維持する。
  3. 非ループバックの `http://` 明示時は Connect 前に確認を挟む。判定は純関数（例: `endpoint_is_cleartext_remote`）に切り出してテストする。
  4. [trust-boundary.md](../architecture/trust-boundary.md) に「client → auth / world の輸送路」の行を足す。
- **完了条件**: 既存の `expand_*` テスト（L814-870）を更新し、非ループバックの平文既定が無いことを否定系テストで固定する。
- **担当**: client/app（修正量は小さい）。

### 2. 通報証拠の削除再試行（W2 · -2）

- **現状**: `settle_lost_flip`（`world-server/lib/world/moderation/voice_reports.ex` L414-430）で `ClipStore.delete` の結果を捨てる。削除も失敗すると、行を起点とする purge が拾えない。
- **対応**:
  1. 削除失敗時は、行の消失後でも「削除待ち」の墓標（キーと理由と試行回数）を永続化する。
  2. purge の対象に墓標を含め、成功するまで再試行する。
  3. 保存と purge／close の競合、かつストア削除が失敗する組み合わせのテストを追加する。
- **完了条件**: 競合・削除失敗の組み合わせで、最終的に私有ストアの残存オブジェクトが 0 になることをテストで確認する。
- **注意**: 証拠の削除契約に関わるため、設計変更は先に差分を提示してレビューを受ける。
- **実装状況**: `voice_report_clip_tombstones`（object key 単位・`revision` 付き）を追加し、`purge/1` が削除成功まで再試行する。DB 障害で墓標も書けない場合と、受付直後に行状態を読めない場合は error ログのみ（非保証として `voice_reports.ex` / `world-server.md` に明記）。

---

## P1 — 品質ゲートと前提の整合

### 3. world の音声ベクタ fixture をローカル CI に通す（W5 · -1）

- **現状**: `World.AudioWireVectorTest` が `../../../protocol/testdata/audio` を読み、`world-server/docker-compose.yml` は `protocol/` をマウントしない。ローカル CI で 3 件が必ず失敗する。
- **対応**:
  1. `world-server/docker-compose.yml` と `.scripts/ci.sh` に `protocol/testdata` の読み取り専用マウントを足す。
  2. テストは環境変数 `ALCHEMY_PROTOCOL_TESTDATA` を優先し、未設定時は相対パスを探し、どちらも無ければ「場所が分からない」と明示して落とす。
  3. `rg 'Path.expand\("\.\./\.\./\.\.'` で、同種のサービス外読み取りを棚卸しする。
- **完了条件**: `ci.sh world` で 437 件が全件通る。
- **実装状況（2026-12-07）**:
  - `world-server/docker-compose.yml` に `../protocol/testdata:/protocol/testdata:ro` を追加。`.scripts/ci.sh` の world ステップで `ALCHEMY_PROTOCOL_TESTDATA=/protocol/testdata` を渡す。
  - 場所の解決は test 専用の `World.TestProtocolTestdata`（`test/support/protocol_testdata.ex`）に分離。env → リポジトリ相対の順で解決し、env が設定済みで存在しない場合はフォールバックせず落とす。どちらも無ければ、試したパスと env 名を示して落とす（skip しない）。この解決順の 4 経路は `protocol_testdata_test.exs` で固定（fixture に依存しない）。`World.AudioWireVectorTest` は `setup_all` で 1 回だけ解決する。
  - コンテナ内ではマウント先（`/protocol/testdata`）がリポジトリ相対の解決先と一致する（Dockerfile の `WORKDIR /app` が前提）。env は、この前提やマウント欠落をフォールバックで見逃さないための明示指定。
  - **棚卸し**（`rg 'Path.expand\("\.\./\.\./\.\.'` と `Path.expand(` 全般を `auth-server`・`assets-server`・`world-server`・`shared` で確認。別形式の相対パスは正規表現では拾えない）: fixture 読み取りは当該テストのみ。`lib` 側の `../../../..`（assets 2 件・world 1 件）はバイナリ探索で対象外。`test_helper.exs`・各 worker・`voice_report_port.ex` は、env → `CARGO_TARGET_DIR` → 相対 `target/` → `PATH`（Docker イメージに同梱）の順で探す。
  - **検証**: Docker で `hex.audit`・`format`・`compile --warnings-as-errors`・`credo --strict`・`mix test`（実測 446 件、437 件の基準に P1-2 と本件のテストが加わる）が green。完了条件の「437 件」は基準値で、以降は実測が増える。
### 4. 依存監査の赤（W4 · -1 · **人に回す**）

- **現状**: `hex.audit` が `ash 3.39.1` の LOW 勧告（EEF-CVE-2026-137446）で失敗する（auth・world）。悪用経路は確認されていない（generic action・policies 未使用）。
- **対応**:
  1. 影響判定の記録（使っている機能の確認）を残す。
  2. Ash の修正版への更新は、**人の承認を得てから**行う。認可に関わるため、更新 PR は自動で作らない。
  3. 更新後、既存テストと監査を両サービスで再実行する。監査ゲートは緩めない。
- **完了条件**: 両サービスの `hex.audit` が通る（承認後）。
- **対応状況（2026-12-07・承認済み）**:
  - **影響判定**: 対象は `Ash.Actions.Action`（generic action の実行）。`world-server/lib`・`auth-server/lib` に `action :name, :type` 形式の generic action は無く、`policies` ブロックも無い。現行コードでは該当経路を通らない（悪用経路なし）。
  - **更新**: 修正版は `ash 3.39.2`（`mix.exs` の `~> 3.39` の範囲内）。`mix deps.update ash` で world・auth の `mix.lock` のみ更新（`ash 3.39.1 → 3.39.2`、推移依存 `spark 2.7.10 → 2.7.11`）。`mix.exs`・監査ゲートは変更なし。
  - **検証**: 両サービスで `mix hex.audit`（勧告なし）・`format`・`compile --warnings-as-errors`・`credo --strict`・`mix test`（auth 200 件 green。world は P1-3 の既知 3 件のみ）。

### 5. OpenSSL・cmake の前提を揃える（W3 · -2、W12 · -1）

- **現状**:
  - relay-agent は `openssl x509 -not_before` / `-not_after` を使うが、README は「OpenSSL 3+」としか書かず、Git 同梱の 3.2.3 で失敗する（`relay-agent/README.md` L35）。
  - `opusic-sys` の cmake・C ツールチェーン・`libasound2-dev` が README と `wsl-setup.sh` に無い。
- **対応**:
  1. README の前提表と Windows・Linux 手順に cmake・C コンパイラ・`libasound2-dev` を書く（`wsl-setup.sh` にも同じ apt を入れる）。
  2. relay-agent の README に「OpenSSL 3.4+」を明記し、起動時に `openssl version` を確認して未満なら明示エラーで止める。
  3. テストは skip ではなく、失敗理由を出して落とす。
- **完了条件**: 新規の Windows・Ubuntu 24.04 環境で README 通りに `ci.sh` の該当ステップが動く。
- **実装状況（2026-12-07）**:
  - **起動ゲート**: `relay-agent/src/openssl_version.rs`。`<OPENSSL_BIN> version` を解析し、OpenSSL 3.4 未満・LibreSSL・実行不能・解析不能のとき、見つかった版と要件と `OPENSSL_BIN` を示して起動を拒否する（`run()` で CA・JWKS・bind より前）。プローブは 5 秒で打ち切り、`3.4.0-alpha1`・`3.1.5+quic` のような接尾辞付きの版も fail-closed で拒否する。判定は版番号のみ（フラグの実機プローブはしない）で、期限・CN の検証は変えていない。
  - **テスト**: 版の解析・判定は純関数テスト（3.2.3・3.0.13・LibreSSL・不正入力の否定系を含む）で固定。テスト用の `openssl_bin()` は、使えない OpenSSL なら skip せず理由付きで panic する（成功した結果は 1 プロセスにつき 1 回だけ確認してキャッシュ。失敗は保持せず、openssl を使う各テストが理由付きで落ちる）。プローブは子プロセスを kill して回収する（プロセスツリーまでは対象外）。
  - **文書**: ルート `README.md` の前提表・Windows 手順・Linux 手順に C/C++ ツールチェーン・cmake・`libasound2-dev`・OpenSSL 3.4+ を追記。`.scripts/wsl-setup.sh` の apt に `cmake`・`libasound2-dev` を追加し、終了時に OpenSSL が 3.4 未満なら警告する。`relay-agent/README.md` に OpenSSL 3.4+ の前提表を追加（`relay-server-wan.md` にも注記）。
  - **残る制約**: Ubuntu 24.04 の apt 版 OpenSSL は 3.0 系のため、`ci.sh relay` は 3.4+ を別途用意して `OPENSSL_BIN` で指す必要がある（README に明記）。完了条件の「README 通りに動く」は、この一手間を含む。新規の Windows・Ubuntu 24.04 環境での通し確認は未実施（手元は Windows＋Git 同梱 OpenSSL 3.5.9 で `cargo test` 46 件 green のみ）。world-server の `MtlsIssuer` は Docker イメージの OpenSSL に依存し、本ゲートの対象外。

---

## P2 — 設計の集中と文書の追随

### 6. オーバーレイ脱スポーンの収束経路（W11 · -1）

- **現状**: 事前検査・world DELETE・ローカル適用が一つの処理に囲われず、共有シーンに行が残る競合では `Reject` とローカル印の解除で終わる（`client/host-server/src/inventory_despawn.rs` L299-361、`host_loop.rs` L521-618）。
- **対応**: `Reject` 後に正本を再取得し、対象 ID の共有ビュー・Scene Store・物理を世代付きで再投影する。競合のテストを追加する。
- **完了条件**: 競合を再現するテストで、Reject 後に Scene Store・物理・共有ビューが一致する。
- **実装状況（2026-12-07）**:
  - **経路**: overlay DELETE 成功後に shared install が stale で行が残る場合（`host_loop.rs`）、edit 経路は従来どおり Reject。そのうえで overlay 印を**残したまま**、専用ワーカー（`overlay-despawn-resync`・有界キュー）が world 正本を再取得し、`DespawnPrepare::Resync` として despawn inbox へ戻す（HTTP は物理スレッドに置かない）。
  - **収束**: 物理スレッドが `apply_overlay_resync`（`inventory_despawn.rs`）で、共有ビュー → Scene Store（`LiveEditLedger::forget_world_absent_entity`。overlay 印が途中で失われても Save の `pending_despawns` を作らない）→ XPBD → reseal の順に揃える。
  - **世代ガード**: 判定は純関数 `plan_overlay_resync`。取得世代より新しい共有ビューは上書きしない（行が無ければ台帳・物理だけ収束、行が残るなら `Superseded` で再取得。最大 `MAX_RESYNC_ROUNDS`=3）。同世代で行だけ残る場合に限り、判定と行の除去を単一の write ロック下で行う（判定〜除去の間に別 install が割り込まない）。
  - **非保証**: 再取得できない（HTTP 失敗・キュー満杯）場合は、共有ビューが既に行を持たなければ共有ビューを正本として同経路で台帳・物理を収束し、行を持つ・共有が常に新しい場合は overlay 印を保ったまま（次の despawn が CanonicalHide に誤誘導され Save が壊れない）諦める。world と共有 seal のずれは次の成功 install まで残りうる。world が当該 ID をまだ列挙する場合は何も除かない（`StillListed`）。Reject 済みの edit は、収束後に行が消えても Accept へ覆さない。world は末尾の overlay ID を再利用しうるため、旧保持者の Resync が新保持者の overlay 印を先に消す窓があり、spawn 適用時（`finish_spawn_physics_ok`）に、Resync が忘れた印に限って再設定して塞ぐ（Save が正当に外した印は復活させない）。同じ窓で新保持者の despawn edit が先に適用されると `NoteLiveDespawn::Failed` として APPLY 拒否に誤倒れしうる（非保証・世代トークンは未導入）。また、再利用 ID の spawn が XPBD 衝突でロールバックし補償 DELETE と Resync が交錯する多重競合では、Scene Store に旧行が残りうる（spawn 側補償経路の既存挙動との相互作用・本件の範囲外。ID 再利用が world の仕様かの確認と世代トークン導入は別課題）。
  - **テスト**: 競合再現（`apply_ready_despawn` が Reject → `apply_overlay_resync`）で共有・台帳・物理が一致、世代の各分岐、`HostLoop::tick` 経由の競合 Reject（印維持・再取得要求を記録・物理と共有は未収束）→ Resync 適用での収束、Superseded の再取得ラウンド上限（`overlay_resync_converges_scene_store_physics_and_shared_view`）。

### 7. UI 状態の集中を分割する（W6 · -1）

- **現状**: `client/app/src/system_ui/mod.rs` が 6,645 行。`dash/state.rs` も接続・資格情報・入室の状態遷移が一つの可変状態に並ぶ。
- **対応**: 画面ごと（Step1・Home・Dash・Report・Voice）の状態機械に分け、テストは `system_ui/tests/` に移す。目安は本体 1,500 行以下。
- **完了条件**: 本体行数の目安を満たし、既存テストが全件通る。
- **実装状況（2026-12-07）**:
  - **分割（挙動は変えない機械的な移動）**: `system_ui/mod.rs` は 6,972 行 → 307 行（いずれも空行込みの物理行数。上の「6,645 行」は空行を除いた数）（`SystemUi` 構造体・`new`・`prepare_dash_frame`・`UiAction`・時計ヘルパ）。残りは `impl SystemUi` を責務ごとの子モジュールへ移した: `pull.rs`（Epoch・階層・ミラー・音声・通報の取り込み）、`dash_sync.rs`（`SharedDashStore` の pull / push・chrome CAS）、`pointer.rs`、`rebuild.rs`、`overlay_ime.rs`（オーバーレイ・公式キーボード・XR IME）、`text_input.rs`、`connection.rs`（接続プロファイル操作とセッション中のナビ門番）、`click/`（`on_click` の前処理と、画面別ハンドラ `nav`・`voice_report`・`worlds`・`step1`・`settings`・`home`）。
  - **テスト**: 130 件を `system_ui/tests/{report,voice,create,layout,step1,settings,keyboard_ime,sync,nav,chrome,auth_form}.rs` へ移し、共有ヘルパは `tests/mod.rs`。移動前後でクライアント全体 793 件（`system_ui` 以外を含む。移動前も 793 件を実測）が全件通り、網羅性の代替テスト `tests/click_coverage.rs` を足して 794 件。
  - **非保証（残件）**: ① `on_click` は画面別ハンドラを順に試す形になり、`WidgetId` の網羅性をコンパイラが検査しなくなった。代わりに `click_coverage` が、全 `WidgetId` が `click/` のどこかに載っていることをソース走査で確認する（アームの中身の正しさまでは保証しない）。未処理の ID は no-op クリックになる。② 画面ごとに状態を持つ状態機械への分割ではなく、`SystemUi`（1 つの可変状態）に対する責務別 `impl` の分割にとどまる。`dash/state.rs`（空行込み 2,053 行）の接続・資格情報・入室の状態遷移は未着手で、`surface/desktop/` の肥大も本件の範囲外。

### 8. 状態表現の並走を縮める（W7 · -1）

- **現状**: 既定 tick で EpochSheet → SimArena の写しが常時動く（`client/host-server/src/sim/mod.rs` L202-208）。期日（Ring3 化 2027-01-31 以降）は文書化されている。
- **対応**: 期日どおり x0117 を開け、まず `Work` への直接書きを dual-write で入れ、sheet との差分をテストで比較する。延期する場合は理由を `scene_store_sim_arena.md` §9 に書く。

### 9. 現行コード地図と保証表を追随させる（W8・W9 · -1 each）

- **現状**: `architecture/current/` に音声帯が無い。`client.md` と `assets-server.md` の非保証に、実装済みの経路が残っている。
- **対応**:
  1. `current/` の `01`・`02`・`06`・`07`・`09` に音声帯を足す。
  2. 横断スライスの完了条件に「クレート・lib 直下モジュールを増やしたら `current/` を更新」を加える。
  3. 保証表は「現行の範囲」と「まだ保証しない UX・運用水準」を分けて書く。
- **実装状況（2026-12-08）**:
  - **音声帯を `current/` に反映**（コード実態から起こした）: `01`（クレート 5 件の依存表・Port に `voice-report-intake`）、`02`（音声パスの新節: Relay 経由で host を通らない送受信・通報アップロード・検証・私有ストア）、`06`（音声・未成年保護帯の新節: 規約版／年齢層／レーティング／P2P 門番・接続監査・通報の受付と保管、Application の子と運用タスク）、`07`（`audio.proto`・`zoning.proto`・`scrub.proto`・`audio_wire`・`voice_report_intake`）、`09`（クレート 5 件の責務）。`08` には `audio-peer` ACL の注記（CN 単位で署名が真正性の根拠）、`README` には更新条件の表を追加した。
  - **完了条件への追加**: ロードマップ README の管理ルールに、クレート・`lib` 直下モジュール群・`.proto`・実行時経路を増減するスライスは完了条件に `current/` の更新を含める、と明記した。保証表は「現行の範囲」と「まだ保証しない UX・運用水準」を分けて書き、実装が入った経路を指す「非保証」は同じスライスで直す、という規則も同じ場所に置いた。
  - **保証表の追随**: `client.md` — Frame 行の「予測補間」を、実装済みの補間時計（x00aa）・手元予測（x00ab）と未実装範囲（user_root 予測・`sim_tick` 時計・ack による Snap 判定・欠落デルタ再送）に分けた。音声バス行の「通報 UI / WAN E2E」を外し、通報フロー・WAN E2E の行（x0153 / x0154 Phase 1・2a）を新設して「現行の範囲外」と「まだ保証しない」を分けた。`assets-server.md` — 実装済みの Folder／Commit（Drive・VCS）・DriveNode・Prefab・Origin Cert を指していた非保証を直し、ヘッダ検疫（`Quarantine.Worker`）の行を足した。pgvector 類似検疫は Proprietary 層としてこのツリーに置かないことを明記した。
  - **非保証（残件）**: ① `current/` は手で追随させる文書で、ドリフトを機械的に検出する仕組みは入れていない（完了条件への記載のみ）。② `04`（auth）・`05`（assets）・`10`〜`12` は、本件の対象（`01`・`02`・`06`・`07`・`09`）の外で、音声帯由来の追記はしていない。`10_client_app.md` の `bus/` 節への `audio*` 追記は未実施。③ `client.md` のうち、本件で直したのは W9 が指した行と音声の行だけで、他の行の精査は未実施。④ 正本文書（`trust-boundary.md` / `world-server.md` / `relay-server.md` / `client.md`）の最終クローズは x0154 Phase 2d の範囲で、本件では行わない。

### 10. ローカル CAS の読取障害を分類する（W10 · -1）

- **現状（評価時点・実装前）**: `assets-server/lib/assets/blobs.ex` L490-552 で、`CAS.read` の失敗を一律 `:not_found` に潰す。→ 下の実装状況で解消。
- **対応**: 欠損（恒久 404）と I/O 障害（リトライ可能な応答・別メトリクス）を分ける。読取認可の判定順序は変えない。
- **実装状況（2026-12-08）**:
  - `Blobs.fetch_local` が `CAS.read` の結果を分類する。`{:error, :not_found}` は従来どおり 404 `not_found`。それ以外（`eio`・`eacces`・`eisdir` 等）は新設の `{:error, :storage_unavailable}` → 503 `storage_unavailable` + `Retry-After: 5`。理由は error ログ（blake3 と理由）のみで応答に出さない。
  - メトリクス: `alchemy_cas_get_storage_errors_total` を新設し、I/O 障害を別集計する。`alchemy_cas_get_errors_total` は既存アラート維持のため I/O 障害も含む（部分集合）。403 はどちらにも計上しない（従来どおり）。
  - 判定順（行の有無 → Grant / PlaceRead / RepoRead → 読取）は不変。テストで、I/O 障害中でも無権限は 403 のままであることを固定した。
  - **テスト**: 欠損 → 404（`Retry-After` なし・別カウンタ不加算）、I/O 障害（パスにディレクトリを置いて `eisdir`）→ 503・ヘッダ・別カウンタ・理由が応答に出ない、`Blobs.fetch` の分類と認可順、行なし（ストレージ破損下でも）→ 404、PlaceRead 通過は 503・非カバーは 403。assets 256 件 green（`format`・`compile --warnings-as-errors`・`credo --strict`・`hex.audit` 含む）。
  - **非保証（残件）**: ① 一時障害と恒久的なディスク破損は区別しない（どちらも 503。`eacces` 等は再試行で直らない）。② `Retry-After` は固定値で、クライアントの自動リトライは対象外。③ `cas_get_errors_total` から欠損だけを引く専用カウンタは置かない。④ s3 の `presign_failed`（500）は再分類していない。⑤ `Assets.Vcs` / `Assets.Drive` の内部 `CAS.read` の失敗処理は本件の範囲外。⑥ 読取失敗の error ログは 1 リクエスト 1 行で、集約・レート制限はしない。⑦ RepoRead 経路の 503 は専用テストなし（PlaceRead と同じ `fetch_object` を通る共通分岐）。

---

## クローズ状況（前回改善計画との対応）

| 前回の対応 | 状況 |
|:---|:---|
| XR キーボードの前景確認・秘密欄の分離 | closed |
| kick × active host の原子化 | closed |
| Dispatcher の単一タイマー・outbox メトリクス | closed |
| despawn の補償・存在集合の一致 | partial（→ #6） |
| Verifier の B 案への更新 | closed |
| lod / edit E2E・ACL CI | closed |
| auth / world の CI ボリューム | closed（当日の失敗は別原因） |
| trust-boundary の行追加 | closed（輸送路の行は #1 で追加） |
| `system_ui` の分割 | partial（→ #7） |
| 状態並走の期日・計測 | partial（→ #8） |

---

## 次回評価で確認すること

- #1（Custom 平文）・#2（通報の削除再試行）が、コードの該当箇所で closed になっているか。
- `ci.sh all` が緑に戻っているか（#3・#4 の承認後）。
- `system_ui/mod.rs` の行数が推移しているか。
- 第2評価者のモデル変更（GPT-5.6 Sol → GPT-6.2 Sol）による GPT 側の採点の差。今回は基準（採点表・観点）の変更ではないため、基準回帰（ルール B）の対象外とした。次回、同一モデルで評価を続けたときの差を見て判断する。
