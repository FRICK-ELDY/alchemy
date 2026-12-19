---
id: x0154
slug: client-voice-report-ui-and-wan-e2e
status: done
---

# x0154 — 当事者音声通報 UI と WAN 音声・未成年保護 E2E

> **ID:** `x0154` · **slug:** `client-voice-report-ui-and-wan-e2e` · **status:** `done` · **area:** `[client, system_ui, world, relay, ci, docs]` · **surface:** `[desktop, vr]` · **depends_on:** `[x014a, x014f, x0152, x0153]`

体感 1 文: 相手の声を先に止め、退出後でも音声あり・なしを選んで通報できる。

根拠: [Protection_of_Minors_in_Calling_Services.md](../Protection_of_Minors_in_Calling_Services.md) Phase 3.4 · Phase 5.2 · [x014f](x014f-client-voice-ring-buffer.md) · [x0152](x0152-client-personal-space-and-voice-ui.md) · [x0153](x0153-world-voice-report-api.md)

---

## 保証する / しない（本スライス）

| 保証する | 保証しない |
|:---|:---|
| Desktop / VR の参加者行・最近の参加者から対象と理由を選び、2段階確認を経て、音声なし、または最大60秒の対象音声を添えて非同期送信できる。本人の送信音声は別の明示選択（既定 OFF）にする | 確定前のアップロード、同席した第三者全員の録音の一括添付 |
| ミュート／ブロックは送信確認なしで使える。退出前に「通報用に保持して退出」を明示操作した場合のみ、対象の RAM 下書きを退出後も最大5分使える。保持しなかった場合や期限切れ後も、直近の参加者メタデータから音声なし通報に進める。最近の参加者は同じログイン内の有界なメモリ履歴とする | 自動録音延長・ディスク保存、通報審査結果の通知センター |
| Hermetic Compose WAN E2E で、(1) `zenohd` 経由の AEAD + Ed25519 署名付き音声送受信、(2) 同室参加者による `sender_sub` 詐称フレームの署名検証破棄、(3) `minor` の `allow_p2p == false` と `ConnectionAuditLog` 記録、(4) 当事者通報の `world-server` 帰属検証成功と偽造クリップ拒否、(5) ミュート済みユーザーが他人のキー式で送るすり抜けの破棄を自動検証する | 実マイク・実スピーカーハードウェアを伴う CI 実行（E2E は合成フレーム／ヘッドレスバックエンドで検証） |
| **負荷・遅延の計測**: Compose は時刻基準を共有した合成入力の送信→ミキサー投入を測る。参加者30人・同時発話5人を負荷シナリオとし、ロス／混雑下も含め p50 / p95、音切れ、帯域、署名検証 CPU を[本スライス](#phase-2c)に記録する。空間同期への影響は Frame 非併走のため**未計測**と明記する。口から耳まで・実際のミュート停止は Desktop と実 HMD の別計測（§6.4）とする | 合成値による実機音質の保証、未計測の30人を公開上限とすること、Frame 併走の空間同期影響を測ったとみなすこと |
| 現行の保証・非保証を [trust-boundary.md](../../0_doc/architecture/trust-boundary.md) などの正本に反映し、計測結果を[本スライス](#phase-2c)に記録する | ダイレクト P2P 実接続（後続波）・連合リモートカタログ |

---

## Phase

| Phase | 内容 | 状態 |
|:---|:---|:---|
| 0 | Slice + 目次 | **done** |
| 1 | Dash 音声通報 UI + 非同期 HTTP 送信 + 単体テスト | **done** |
| 2a | 音声受信系の lib クレート切り出し（`alchemy-voice-bus`）+ `voice-e2e-probe` / Compose WAN E2E 5 シナリオ（肯定系＋なりすまし／改ざん／ミュートすり抜け否定系） | **done** |
| 2b | Relay 切断（直接通信へフォールバックしない・再接続で自マイク再開しない）・鍵世代切替・規約版切替後の再提示 E2E | **done** |
| 2c | 30人／同時発話5人の負荷・遅延計測（`tc netem` でロス／混雑）＋ [本スライス](#phase-2c)へ記録 | **done** |
| 2d | 正本文書（`trust-boundary.md` / `world-server.md` / `relay-server.md` / `client.md`）の最終整合と本スライスのクローズ | **done** |

## 完了条件

1. ユーザーが明示的に通報確定を押さない限り、`POST /api/v1/moderation/voice_reports` が一度も呼ばれない。
2. 相手の退出後、自分の退出後（下書きあり／なし）、下書き期限切れで意図どおりの添付または音声なし通報ができる。エラー時は送信内容を示し、再試行で重複受付しない。確定画面に対象、添付範囲、本人音声の有無、送信先を表示する。
3. WAN E2E スクリプトで上記 5 シナリオ（正常通話中継・同室なりすまし破棄・minor P2P 無効＋監査ログ・通報成功＋偽造拒否・ミュートすり抜け破棄）がすべて緑で通る。
4. 負荷・遅延 E2E が p50 / p95 遅延・帯域・検証 CPU 時間を出力し、[親計画書 §6.2](../Protection_of_Minors_in_Calling_Services.md#62-数値目標と計測範囲)の計測条件に沿った結果が[本スライス](#phase-2c)に記録される。
5. 通常時・Relay 切断時に実接続先を確認し、直接通信へフォールバックしないこと、再接続で自マイクが再開しないことを検証する。ミュート時は受信数だけでなく待機音・ミキサー出力も検証する。
6. アーキテクチャ正本（`trust-boundary.md` / `world-server.md` / `relay-server.md` / `client.md`）に現行の保証・非保証を反映し、本スライスの状態を更新する。
7. クローズドαの E2E では、鍵世代変更を検知した端末が停止し、新世代へ切替後に旧鍵の音声を受理しないことを確認する。公開判定では別に、昇格拒否／別ルーム化、キック時の停止境界、空間ホストからの鍵分離と帰属、未成年向け可聴範囲、通報審査の運用を [親文書 §6.4](../Protection_of_Minors_in_Calling_Services.md#64-公開音声の判定条件) に沿って検証する。
8. 規約を提示した版と同意先が一致すること、版切替後の再提示を検証する。対象ユーザーの音声がない場合でもミュート／ブロック／通報は使え、規約再同意待ちで直近の被害を報告できなくならないことを確認する。

---

## Phase 1 実装メモ（done）

完了条件のうち **1・2 と、5・8 の client 側（UI・送信経路）** を満たす。**3・4・6・7 と 5・8 の WAN／実接続側は Phase 2**。

### 何を保証するか（Phase 1）

- **確定前の送信ゼロ**: `ReportFlow` は `Confirm` 段階（または再試行可能な `Failed`）以外の `Send` を `Refused` で拒否する。確定画面を経ずに HTTP に到達する経路はない。
- **冪等再試行**: `Confirm` で本文（`VoiceReportClip` protobuf）と `request_id` を凍結し、再試行は同一バイト・同一 `request_id`。`Back` で新しい `request_id`。x0153 の `(reporter_sub, request_id)` + 内容指紋で重複受付しない。
- **音声の明示性**: 対象音声は既定 ON（保持時）、本人音声は既定 OFF かつ対象音声と併せてのみ ON にできる。確定画面に対象・添付範囲（秒）・本人音声・送信先を表示。
- **退出後の通報**: 直近参加者メタデータ（`≤ 64`・30 人部屋で退出者を追い出さない上限、同ログイン内のメモリのみ）から音声なし通報に進める。ピッカーは 6 件ずつページ送りし、先に退出した人にも到達できる。「通報用に保持して退出」を明示した場合のみ対象の RAM 下書き（≤ 5 分）が退出後も残り、期限切れは UI の定期 pull（`prune`）が解放する。サインアウトで全て破棄。
- **凍結コピーの寿命**: Confirm／Failed で凍結した添付は、元（ライブ buffer は退出まで、保持下書きは破棄・期限切れまで）が消えた時点で破棄して Details に戻す（再確認で音声なしになる）。送信中（≤ HTTP タイムアウト 45 s）のバイトだけは完了まで残る。Details に戻った理由は 1 行の通知で示す。Presence の最近参加者更新も、受信前に読んだ「入室区間カウンタ」が Leave で変わっていれば破棄する。
- **送信結果の帰属**: 試行番号と下書き ID はセッションをまたいで単調増加。閉じたダイアログの遅れた結果は新しい送信にも新しい下書きにも作用しない。
- **モーダル下の入力遮断**: 通報ダイアログ表示中は背後ページへの文字入力・IME・スクロール・Enter を通さず、下部タブ押下はダイアログを閉じるだけ（遷移は 2 回目）。
- **トークン無し・失敗**: アクセストークン欠落や通信失敗は見える再試行可能な失敗として表示し、秘密（トークン・URL クエリ）は表示・ログに出さない。

### 保証しない

- 送信中にダイアログを閉じた後の失敗表示（送信自体は完走し使った下書きは解放するが、失敗は見えず、再通報は新しい `request_id`）。再試行可能な失敗から Back した後の `request_id` 再利用（内容が変わり得るため新規採番）。
- 凍結元が消えて自動的に Details へ戻った場合（退出・下書き破棄・期限切れ）の `request_id` 再利用。直前の試行が実は受理済みで応答だけ失われていた場合、再確認後の送信（音声なし）は別件として受理され得る。
- 通報用に切り出した中間コピー（`freeze` 内の下書き複製）のゼロ埋め。凍結本文は送信成功時／破棄時にベストエフォートで消す。
- 退出後の期限切れ下書きの解放は UI の定期 pull（描画ループ）に依存する（描画停止中は次の pull／入室／サインアウトまで残るが、`has_draft` で使用はできない）。
- 送信の到達性（サーバ側の受理は x0153 の責務）。実マイク／実 HMD／実 WAN は Compose Phase 2 の対象外（公開判定は §6.4）。
- 通報審査結果の通知、ディスク保存、同席した第三者全員の一括添付。

### 構成（触ったファイル）

| 層 | ファイル | 責務 |
|:---|:---|:---|
| 状態機械 | `client/app/src/voice_report.rs` | `ReportFlow`（最近の参加者・段階・凍結添付・送信スレッド・スナップショット）。UI は状態を持たず pull する |
| HTTP | `client/app/src/voice_report_api.rs` | `submit`（ureq・45 s・再試行可否分類・メッセージの無害化）。新規依存なし |
| UI | `client/app/src/system_ui/dash/report.rs` · `report_ui.rs` | モーダル描画とヒット→`ReportOp` の適用。Voice パネルの `Report...`、Settings の Safety 欄から開く |
| 配線 | `system_ui/mod.rs` · `surface/desktop` · `surface/xr/core.rs` | `UiAction::Report` / `ReportKeepAndLeave`（保持してから既存の Leave） |
| ring | `client/voice-clip/src/ring.rs` | `held_frames`（コピー無しの件数）・`draft_remaining` |
| 結線 | `bus/presence.rs` · `voice_control.rs` | Presence から最近の参加者を更新、Leave / sign-out で破棄範囲を分ける |

ロック順: `ReportFlow.inner` → ring（音声スレッドは `ring` → `presence_gen_rev` を取る）。Presence スレッドは sub 一覧をコピーして **Presence 系ロックをすべて解放した後に** `note_presence` を呼ぶ（保持したまま呼ぶと 3 スレッド循環になる）。音声スレッドは flow ロックを取らない。

### Phase 2 に残すもの（当時）

Hermetic Compose WAN E2E・30 人負荷／遅延計測・正本整合・鍵世代変更の E2E → Phase 2a–2d で完了。公開判定（§6.4）は本スライス外。

## Phase 2 設計判断

| 論点 | 決定 | 理由 |
|:---|:---|:---|
| E2E が通すクライアントコード | 署名検証・ミュート再照合・ミキサー投入を `client/app/src/bus/` から lib クレートへ切り出し、probe から本番コードを呼ぶ（実装は既存 `e2e-probe` と分けて `voice-e2e-probe`。音声依存（Opus / ALSA）を hermetic ジョブに持ち込まない） | `client/app` は bin 専用で外から呼べない。protocol 直叩きの再実装では「本番クライアントがすり抜けを破棄する」こと・待機音／ミキサー出力（完了条件 5）・旧鍵不受理（同 7）を証明できない |
| 負荷・遅延計測の CI 上の扱い | `workflow_dispatch`／nightly の記録専用ジョブ。閾値で落とさない | 共有ランナー（2〜4 vCPU）では p95・検証 CPU がぶれる。PR ゲートは 2a／2b の機能 E2E のみ |
| ロス／混雑の再現 | `tc netem`（対象コンテナに `NET_ADMIN`） | 新規イメージ依存を増やさない |
| 実機（Desktop・実 HMD）の口から耳まで・実ミュート停止 | Phase 2 の完了条件に含めない。本スライスには Compose の値を実機計測と区別して記録する | §6.4 のとおり実機・実 WAN の実測は公開判定側の作業 |
| 完了条件 7 の後半（公開判定） | Phase 2 の対象外 | §6.4 で公開前の後続スライス／リリース作業と定義済み |
| 未成年テストユーザー | `auth-server/priv/repo/seeds.exs` に `minnie`（シード時点で 15 歳 → `age_tier: "minor"`、パスワード `Password1`）を追加済み | 固定日付だと数年で成人になるため、実行日から 15 年前を誕生日にする。CI は `down -v` で毎回作り直す |
| `ConnectionAuditLog` の確認経路 | `docker compose exec world` 経由で読む（HTTP 取得口は足さない） | 監査ログを外部 API に晒さない。E2E スクリプトは `exec` の結果だけを判定に使う |

## Phase 2a 実装メモ（done）

完了条件 **3**（5 シナリオ）を満たす。2b・2c・2d はそれぞれ後続メモ参照。

### 何を保証するか（Phase 2a）

- **本番コードを通す**: 受信ゲート（Fast Discard → AEAD → Ed25519 → リプレイ → 可聴性再照合 → ジッタ → ミキサー）、送信経路、音声スレッドは `client/voice-bus`（`alchemy-voice-bus`, MPL-2.0, `forbid(unsafe_code)`）へ移した。GUI クライアントと `voice-e2e-probe` は同じ `spawn_audio_bus_with` を呼ぶ。クライアントに残るのは `SharedState` の `VoiceEnv` 実装、本番デバイス選択（`bus/audio.rs`）、通報フロー込みの `VoiceRuntime`。
- **5 シナリオ**（`client/voice-e2e-probe`、`smoke-compose-wan-e2e.sh` の trust-probe 後に `.scripts/smoke-voice-wan-e2e.sh` から実行。mTLS zenohd・本物の world / auth、専用ルーム `wanv`）:
  1. alice のマイク → 送信経路 → Relay → bob の受信ゲート → bob の通報リングとスピーカー（ヘッドレスデバイス）に届く。
  2. carol（room key 保持）が alice のキー式へ自分の鍵で署名したフレームを流す → bob で `BadSig` が増え、再生数・リングは増えない。
  3. minnie の access token の `age_tier` が `"minor"`（alice は `"adult"`。world が年齢層を導く claim を未検証で覗く）で、全参加者（minnie を含む）の Room Token 発行応答が `allow_p2p == false`（応答 JSON のフィールド。署名済み JWT の claim ではない）。minnie の発行は `docker compose exec world mix world.audit.issuances`（帰属項目のみ・IP 等は出さない）で `(sub, room, session_pub, epoch)` 行を引き、Token の `jti` と一致を確認する。
  4. bob がリングから alice のクリップを切り出して通報 → 201 / `has_clip`。ペイロード 1 バイト改ざんは `invalid_signature`、未発行鍵を名乗るクリップは `attribution_mismatch` で 422。
  5. bob が carol をミュート（直前に carol の正規フレームが再生されることを確認）→ carol 自身のキー式は `Silenced`、alice のキー式は `BadSig`。どちらも再生数・リングに入らない。
- **判定はゲート計数で行う**: 新しい `VoiceEnv::on_rx_stats`（既定は無視）で 5 s ごとの受信ゲート計数を受け取り、`played`（ジッタバッファ投入数＝再生経路）と破棄理由で肯定・否定を判定する。肯定系のスピーカー到達は `NullAudioBackend::sunk_samples`（ミキサーが有音を出したときだけ増える）で見る。
- **ゼロアロケーション検査**は `client/voice-bus/tests/hot_path_no_alloc.rs`（計数アロケータは `unsafe` が要るので統合テストに隔離）。

### 保証しない（Phase 2a）

- Presence / host-server 経由の鍵配布（probe は自分で発行した Token の `session_pub` を peer に入れる。Presence 配送は voice bus の非保証のまま）。
- WAN 品質（遅延・ロス・混雑は 2c）、切断・再接続・鍵世代切替（2b）、再生音の中身（到達のみ）。

### 構成（触ったファイル）

| 層 | ファイル | 責務 |
|:---|:---|:---|
| lib | `client/voice-bus/src/{audio,audio_env,audio_rx,audio_tx,voice_control,friend_cache,peer_presence,test_support}.rs` | ゲート・送信・スレッド・ポリシー。`test_support` は `test-support` feature（client は単体テストの dev-dependency でのみ要求。workspace 一括ビルドでは feature 統合で混入しうるが、client の非テストコードから呼ばない） |
| client | `client/app/src/bus/{audio,audio_env}.rs` · `voice_control.rs` · `content_rating.rs` | 本番デバイス選択、`SharedState` の `VoiceEnv`、`VoiceRuntime`（`leave_room` / `sign_out` + 通報フロー）、`AgeTier` → DSP 層の変換 |
| probe | `client/voice-e2e-probe/src/main.rs` | 5 シナリオ（新規外部パッケージなし。`base64` は lockfile 既存） |
| world | `world-server/lib/mix/tasks/world.audit.issuances.ex` | 監査行の帰属項目だけを JSON 行で出す運用タスク |
| CI | `.scripts/smoke-voice-wan-e2e.sh` · `smoke-compose-wan-e2e.sh` · `check-wan-acl-e2e-coverage.sh` · `e2e-compose.yml` · `rust-ci.yml` | 実行・タグ検査・パスフィルタ・`cmake` / `libasound2-dev`・forbid 一覧 |

## Phase 2b 実装メモ（done）

完了条件 **5**（Relay 切断時の実接続先・自マイク非再開）、**7** のクローズドα側（鍵世代検知停止・旧鍵不受理）、**8**（規約提示版一致・版切替再提示・再同意待ちでも音声なし通報可）を満たす。2c・2d は後続メモ参照。

### 何を保証するか（Phase 2b）

- **切断でミュート**: 一度でも `routers_zid` を見たあと空になったら（およびライブ中の `put` `Failed`）`VoiceControl::on_relay_lost` でマイクをミュートし pending 承認を捨て、送信ゲートを `RelayLost` で閉じる。自動再接続だけでは送らない（明示 unmute + approve が要る）。peer モード単体試験は router を見ないのでこの門は発火しない。
- **P2P へ落ちない**: 切断中・再接続後とも `session.info().peers_zid()` は空（Router のみ）。音声バスは渡された Relay セッション以外に接続を開かない。
- **鍵世代**: owner の `POST …/room_key/rotate` → probe が unarmed（停止）→ 新 epoch の Token で commit → 旧 AEAD は `Aead` 破棄、新 AEAD は再生・リング到達。
- **規約版**: auth が非 test でも `TOS_VERSION`/`TOS_URL` を読めるようにし、Compose で auth→world 順に版 B を recreate。提示 A の POST は 409+B、旧 JWT の `/tokens` は 403 `tos_reconsent_required`、空ボディ通報は 201、B 同意後に Token 再発行可。終了時に版を組み込み既定へ戻す。

### 保証しない（Phase 2b）

- Desktop/XR の規約ダイアログ描画そのもの（HTTP 契約とサーバ門番のみ。UI は x014a 単体テスト済み）。
- Presence / Manifest 経由の本番 epoch 検知ループ（probe は unarmed→commit で同じ停止／切替境界を脚本）。
- 切断中に `recv` がセッション終了扱いに倒れた場合のバス再生成（本シナリオは `routers_zid` 空→ミュートを主経路とする）。
- tick 間に完了する極短の切断／再接続で empty sample が取れない場合のミュート（非保証として音声バスに記載）。

### 構成（触ったファイル）

| 層 | ファイル | 責務 |
|:---|:---|:---|
| audio-io | `gate.rs` · `engine.rs` | `BlockReason::RelayLost`、`revoke_transmit` |
| voice-bus | `voice_control.rs` · `audio_tx.rs` · `audio.rs` | `on_relay_lost`、`TxStep::RelayLost`、gate 閉鎖 |
| probe | `voice-e2e-probe/src/main.rs` | シナリオ 6–8（rotate / zenohd stop-start / ToS bump） |
| auth | `config/runtime.exs` | 非 test でも `TOS_VERSION`/`TOS_URL` |
| compose / CI | `docker-compose.e2e.yml` · `smoke-voice-wan-e2e.sh` · `check-wan-acl-e2e-coverage.sh` | env 配線・COMPOSE_* export・カバレッジタグ |

## Phase 2c

<a id="phase-2c"></a>

実装メモ（**done**／完了条件 **4**）。計測ハーネス・シード・記録専用 CI と下表の初回数値記入まで完了。記録 run: [47999171865](https://github.com/FRICK-ELDY/alchemy/actions/runs/47999171865)。

### 何を保証するか（Phase 2c）

- **計測単位**: 同一ホスト上の `voice-e2e-probe`（`VOICE_E2E_MODE=load`）が、共有壁時計の `AudioFrame.timestamp_ms` → 受信ゲートのミキサー投入（`VoiceEnv::on_frame_played`）を測る。口から耳まで・実機ミュート停止は含めない（§6.4）。
- **シナリオ**: シード済み `voice01`…`voice30` が同室 join（計測中の `/register` なし）。同時発話 5（`voice01`–`voice05`）、残りは受信のみ。本番と同じ `spawn_audio_bus_with`。
- **条件**: `baseline`（netem なし）／`loss`（`tc netem loss 5%`）／`congested`（`delay 50ms 20ms` + `loss 2%`）。`tc` は zenohd の netns に alpine sidecar で適用（`NET_ADMIN` は load overlay）。
- **出力**: p50／p95（ms）、played／dropout、受信帯域（KiB/s 換算）、Ed25519 verify CPU（区間合計 ns → 測定壁時計に対する概算 %）。JSON 1 行（`VOICE_LOAD_JSON=…`）を記録専用ジョブが artifact 化。
- **CI**: `.github/workflows/voice-load-e2e.yml` は `workflow_dispatch`／nightly のみ。**閾値で落とさない**（PR ゲートは 2a／2b の機能 E2E）。

### 保証しない（Phase 2c）

- 合成値を公開人数上限や口→耳 SLA とみなすこと。共有ランナー（2〜4 vCPU）では p95・verify CPU がぶれる。
- host-server Frame との同時走行による空間同期レイテンシ（本プローブは音声バスのみ。空間同期への影響は「Frame 非併走・未計測」と記録）。
- Presence 配送・実マイク／実 HMD。

### 構成

| 層 | ファイル | 責務 |
|:---|:---|:---|
| seeds | `auth-server/priv/repo/seeds.exs` | `voice01`…`voice30`（adult・`Password1`） |
| voice-bus | `audio_env` / `audio_rx` | `on_frame_played`、`RxStats.{bytes_opened,verify_ns,verify_count}` |
| probe | `voice-e2e-probe/src/load.rs` | 30 人負荷・条件別 JSON |
| compose | `docker-compose.e2e.wan.load.yml` | `NET_ADMIN` + 短窓レート緩和（load 専用） |
| scripts | `smoke-compose-voice-load-e2e.sh` · `smoke-voice-load-e2e.sh` | netem 3 条件＋計測 |
| CI | `.github/workflows/voice-load-e2e.yml` | 記録専用 |

### Compose 計測結果

条件は[親計画書 §6.2](../Protection_of_Minors_in_Calling_Services.md#62-数値目標と計測範囲)。数値は **GitHub-hosted `ubuntu-latest` 上の Compose**（合成入力・ヘッドレス）。口→耳や公開判定には使わない。

| 条件 | 参加者 / 発話 | 測定窓 | samples | p50 (ms) | p95 (ms) | played | jitter_drops | recv KiB/s /rx | verify CPU ≈% /rx | 備考 |
|:---|:---|:---|---:|---:|---:|---:|---:|---:|---:|:---|
| baseline | 30 / 5 | 20 s | 1805 | 6020 | 11269 | 1898 | 5968 | 2.390 | 117.7 | shared runner・合成。公開 SLA には使わない |
| loss (5%) | 30 / 5 | 20 s | 1835 | 5078 | 5652 | 1934 | 6163 | 2.444 | 117.0 | ロスは主に played／drops で見える |
| congested (50±20 ms + 2% loss) | 30 / 5 | 20 s | 1450 | 7965 | 9687 | 1553 | 6587 | 2.468 | 118.0 | netem は Relay IF 双方向に乗るため片道ラベルより大きく見えうる |

表の帯域・verify % は **受信パイプライン 1 本あたり**（30 本合算を人数で割った値）。`jitter_drops` は NotPlayable/OutOfOrder/Codec のみ（ワイヤ未達は含まない）。

空間同期への影響: **本プローブでは Frame 経路を併走させていない**（未計測）。音声側の指標のみ上表。

再計測: `gh workflow run "Voice load E2E (x0154 Phase 2c)"` → artifact `voice-load-results`。ローカルは `bash .scripts/smoke-compose-voice-load-e2e.sh`（Linux／Docker＋`NET_ADMIN`）。

## Phase 2d 実装メモ（done）

完了条件 **6**（正本への保証・非保証反映と本スライスのクローズ）を満たす。完了条件 **7** 後半・**§6.4 公開判定**は対象外のまま（親文書どおり後続／リリース作業）。

### 何を保証するか（Phase 2d）

- [trust-boundary.md](../../0_doc/architecture/trust-boundary.md) に `…/audio/*`・x014a／x014b／x0151／x0153 行を x0154 実装後の事実へ更新し、**x0154 HTTP 行**と参照スライス（x0152–x0154）を追加した。
- [world-server.md](../../0_doc/architecture/world-server.md) から「未配線の通報 UI」「Relay 観測は world の宿題」表現を除去し、定数 `allow_p2p`・ToS・通報の Compose 検証範囲を client／本スライス参照に寄せた。
- [relay-server.md](../../0_doc/architecture/relay-server.md) は帯域／低遅延／空間同期を非保証のまま、Compose 音声遅延は記録のみ・Frame 非併走・P2P 禁止は client／world の責務と明記した。
- [client.md](../../0_doc/architecture/client.md) で 2b／2c を「まだ保証しない」から保証列へ昇格し、非保証を実機・§6.4・Frame 併走・永続ミュート等に限定した。`voice-bus`／`voice-e2e-probe` をレイアウト表へ追加した。

### 保証しない（Phase 2d）

- Compose 数値の正本へのコピーや公開 SLA 化。
- 「空間同期への影響を計測した」「zenohd が P2P を禁止した」といった製品主張。
- §6.4（実 HMD／実 WAN・公開人数・審査運用など）のクローズ。

← [目次](../README.md) · [x014f](x014f-client-voice-ring-buffer.md) · [x0152](x0152-client-personal-space-and-voice-ui.md) · [x0153](x0153-world-voice-report-api.md) · [親文書](../Protection_of_Minors_in_Calling_Services.md)
