---
id: x0153
slug: world-voice-report-api
status: done
---

# x0153 — 当事者録音クリップ通報受付 API と送信者帰属検証・隔離保存

> **ID:** `x0153` · **slug:** `world-voice-report-api` · **status:** `done` · **area:** `[world, protocol, docs]` · **depends_on:** `[x0149, x014c]`

体感 1 文: 音声がなくても通報でき、明示的に添えられた音声は署名を検証して隔離保存される。

根拠: [Protection_of_Minors_in_Calling_Services.md](../Protection_of_Minors_in_Calling_Services.md) Phase 3.4 · §5.1 候補1 · §5.5 候補1 · [x0149](x0149-audio-wire-contract.md) · [x014c](x014c-world-connection-audit-log.md)

---

## 保証する / しない（本スライス）

| 保証する | 保証しない |
|:---|:---|
| モデレーション専用隔離ストレージ Behaviour `World.Moderation.ClipStore` を新設し、公開 `assets-server` CAS と完全分離する（dev/test はローカル隔離ディレクトリ、prod は既存 `:req` + `:crypto` SigV4 で R2 非公開バケットへ PUT・新規 Hex 依存ゼロ） | 公開 URL 発行や一般ユーザーからのクリップ再取得 API（証拠保全専用・非公開） |
| `POST /api/v1/moderation/voice_reports`（auth JWT 必須＋専用短長窓レート制限）に、対象・部屋・理由（`grooming_minor` / `extortion_crime` / `harassment` / `nsfw_in_all_ages`）と、任意の `VoiceReportClip`（最大60秒）を送れる。音声なし通報に音声オブジェクトは作らない | 通報を確定していない平常時の音声収集 |
| 通報者・対象の同室・同 epoch での発行有効期間の重なりを検査する。添付ありの場合、フレーム／チェックポイントの `(sender_sub, session_pub, epoch)` が [x014c](x014c-world-connection-audit-log.md) の発行行と一致し、署名が OTP の Ed25519 で検証できることを要求する。文脈として添付された本人音声にも同じ条件を適用する | 実際の入退室・同席・聴取・発話した人物や発話時刻の証明、AI 音声認識・自動制裁 |
| `AudioCheckpoint`（[x0149](x0149-audio-wire-contract.md)）は、署名済み `seq` 順で範囲の全数が揃ったときだけダイジェストを照合する。署名不正、連番の重複、全数が揃った区間の矛盾は拒否し、未着・部分区間・チェックポイントなしは照合不能と表示する | 欠番原因、切り出し外の省略、提出された並びが実際の到着順であることの証明 |
| `timestamp_ms` は申告値として監査行の有効期間（時計ずれ既定 ±120 秒）と整合を検査する。受信側での保持窓は単調時刻、API では別途、区間の申告幅・フレーム数・バイト数・各ストリームの署名済み `capture_tick` 幅を有界にする | 申告時計で独立に証明された60秒の現実時間や、異なる端末の発言順序 |
| `voice_reports` テーブルにはメタデータ・隔離オブジェクトキー・`clip_blake3`・フレーム数・時間窓・欠番統計、および照合に必要な資格発行項目（[x014c](x014c-world-connection-audit-log.md)）のみを記録し、DB 本体には音声バイナリを入れない | 運営モデレーション管理 Web ダッシュボード |
| **保持と閲覧統制**: クリップと通報メタデータは設定 `:world, :voice_report_retention_days`（既定 180日。運用で変更可能）経過後、またはオペレータによる案件クローズ後に `ClipStore` と DB から削除する。クリップ取得は HTTP に公開しない運営内部の取得経路（`mix` タスク等）に限り、取得のたびに「誰が・いつ・どの通報を」閲覧したかをアクセス監査行として記録する | 削除後の復元、捜査機関への提出手続きそのもの（運用手順） |

---

## Phase

| Phase | 内容 | 状態 |
|:---|:---|:---|
| 0 | Slice + 目次 | **done** |
| 1 | `ClipStore` + `voice_reports` migration + Ed25519 / `ConnectionAuditLog` 帰属検証 + `POST /api/v1/moderation/voice_reports` + 肯定／否定系テスト | **done** |

## 完了条件

1. 正規の `session_key` で署名され `ConnectionAuditLog` に一致する 60秒以内のクリップが `201 Created` で受理され、隔離ストレージへの保存と DB メタデータ記録（`clip_blake3` 含む）が完了する。
2. 第三者の鍵で対象者を詐称した添付、改ざん、60秒超過、同じ部屋・epoch に有効期間が重なる資格発行記録のない通報を拒否し、隔離ストレージに残さない。正規の音声なし通報はクリップなしで受理する。
3. レート制限超過時に `429` が返る。
4. 新規 Hex 依存を追加していない。
5. 窓内で被通報者の `session_pub` が 2 種類混在し、両方が監査行に存在するクリップが受理される。
6. 完全一致する区間・全数あるのに矛盾する区間・欠番あり・チェックポイントなしを区別し、後二者を「完全性確認済み」と扱わない。違う epoch の発行記録は照合に使わない。
7. 保持期間を超えた通報がクリップ・メタデータともに削除され、クリップ取得操作ごとにアクセス監査行が作られるテストが通る。
8. [trust-boundary.md](../../0_doc/architecture/trust-boundary.md) と [world-server.md](../../0_doc/architecture/world-server.md) に通報 API・送信者帰属検証・隔離保存境界を追記する。
9. 入口で本文の実受信バイト数と読取時間を制限し、既存の汎用 `Plug.Parsers` / PoP 用 raw-body 保持に大きな本文を先に渡さない。デコード前後の上限と署名検証の同時実行上限をテストする。新規 Hex 依存なしで Protobuf・BLAKE3 を扱うため、`alchemy-protocol` を使う専用の有界 Rust Port でクリップ解析・ダイジェスト算出を行う。Manifest 用 Port とは分離し、OTP 側で発行記録照合・署名検証を行う。
10. 同じ通報者の同じリクエスト ID・同一内容の再試行は同じ受付結果を返す。DB と `ClipStore` の部分失敗では受付済みと返さず、保存途中のオブジェクトは再試行または回収できる。削除失敗も再試行し、ユーザー操作なしに別件の通報を作らない。
11. 本番は HTTPS 転送と隔離先の保存時暗号化・最小権限を確認する。検証サービスが添付内容を読める方式であり、運営からも復号不能な E2EE とは呼ばない。運用手順には審査責任者、取得権限の分離、アクセス監査と保存・削除の確認を含める。

## 実装メモ

- **Rust（`alchemy-protocol`）**: `voice_report_intake.rs` / `bin/voice_report_intake.rs`（`voice-report-intake --serve`・Erlang `{:packet, 4}`）。`decode_voice_report_clip_checked` でバイト上限・件数事前走査・デコード後上限を適用し、`seq` 昇順に並べ替え、重複 `seq`・退行 tick・重複ストリーム・重なるチェックポイント・弱い `session_pub`・空 room / stream を拒否する。各チェックポイントは**自身の区間のみ**を `audit_checkpoint` で照合（`verified` / `incomplete` / `digest_mismatch` / `span_mismatch` / `context_mismatch`）し、署名検証用の正規バイト列と BLAKE3 を応答に載せる（応答レイアウトはモジュール docs・先頭 `VR1`）。拒否は `!code: detail`（HTTP には安定コードのみ）。Manifest 用 Port とはバイナリ・パーティション・パケット上限（`min(env, 8 MiB)`）とも別。
- **OTP**: `World.Moderation.{VoiceReportPort（PartitionSupervisor・遅延 open）, VoiceReportIntake（応答 parser）, VoiceReportVerifier（発行行照合・Ed25519・サマリ）, VerifySlots（ETS カウンタ・同時 `:voice_report_verify_concurrency`＝2）, VoiceReports（受付・取得・クローズ・purge）, VoiceReportPurger, VoiceReportConfig（既定値とクランプ）, ClipStore（facade）+ ClipStore.{Local, R2, Unconfigured}, SigV4}`。Ed25519 は `:crypto`、SigV4 も `:crypto` + 既存 `:req`（**新規 Hex 依存なし**）。
- **本文**: `DeferVoiceReportBody`（Endpoint・`Plug.Parsers` の前）が対象ルートの `body_params` を取得済みにし、汎用パーサ／`CacheBodyReader` が本文を読まない。controller は認証・RL の後に `VoiceReportBody.read/1`（content-length 事前拒否・64 KiB チャンク・実受信バイト数と総時間の上限）。
- **帰属の束縛**: `check_shared_issuance/3` は重なりペアごとの `shared_window`（epoch・開始・終了）を返し、`verify_clip/2` は各ストリームの epoch が共有 epoch であり全フレーム `timestamp_ms` がその窓（±skew）内にあることを要求する（送信者個別の行照合に加えて）。窓は epoch 別の区間マージ＋二点走査で求め（行ペア列挙なし・O(n log n)、`IssuanceWindows`）、フレーム時刻の被覆判定も整列スイープ。ケースへ保存する帰属スナップショットはストリームの時刻範囲に重なる行のみ。クリップ全体幅の上限は `max_clip_width_ms` + 2×時計ずれ許容（両端末が逆方向にずれ得る。端末間の時計差で正当なクリップを落とさない）。`integrity` は `seq` 欠番・未完了チェックポイントがあれば `verified` にならない。`/voice%5Freports` のようなパーセントエンコード表記も `WorldWeb.VoiceReportRoute` で同一ルートとして扱い、本文先読み回避とレート制限の両方を適用する（`Plug.Conn.path_info` は未デコード・Router はデコード）。`PrivateFile` は 0600 を書込前に設定し、`World.Release` / Mix タスクの出力ファイルも同様。R2 は endpoint（裸のオリジンのみ）と bucket 名を検証する。
- **冪等・部分失敗**: `(reporter_sub, request_id)` UNIQUE ＋内容 fingerprint（room・target・reason・本文の SHA-256）。音声付きは `pending` 挿入 → `ClipStore.put` → `accepted`。成功応答は `accepted` 行のみ。同一内容の再試行は `pending` を再開（`ClipStore.put` は同一キーへの上書きで冪等）、内容違いは 409。`pending` が 1 時間超なら purge が回収（オブジェクト→行）。purge は削除前に各行を `closed_at` で**先に確保（claim）**するため、確保後の再送は `report_closed`（409）になり、`accepted` へ遷移しない（stale `pending` は `status=pending AND closed_at IS NULL` の条件付き UPDATE が 1 行のときのみ回収）。確保後に書かれたオブジェクトは再送側が削除する。**保証しない**: 削除後の冪等性（tombstone なし。削除済みの `request_id` は新規通報になる）。
- **保持・取得**: purge は保持超過（`:voice_report_retention_days`・既定 180）・`closed_at` あり・stale `pending` を**クリップ→行**の順で削除し、オブジェクト削除失敗は行を残して次回再試行。取得／クローズは `voice_report_access_logs` に先に書き、書けなければ失敗（fail-closed）。取得は HTTP に出さない（`mix world.voice_report.fetch|close`、release は `bin/world rpc 'World.Release.voice_report_fetch(…)'`）。
- **prod 設定**（`runtime.exs`）: `WORLD_VOICE_REPORT_R2_ENDPOINT`（https 必須）/ `_BUCKET` / `_ACCESS_KEY_ID` / `_SECRET_ACCESS_KEY` / `_REGION`、**`WORLD_VOICE_REPORT_R2_ENCRYPTION_ACK=true`（保存時暗号化・最小権限の確認宣言）が無いと起動しない**。ENDPOINT 未設定なら `Unconfigured`（音声付き通報は 503・音声なし通報は受理）。`VOICE_REPORT_INTAKE_BIN` / `WORLD_VOICE_REPORT_RETENTION_DAYS` / `WORLD_RATE_LIMIT_VOICE_REPORT_*`。
- **CI / Docker**: `world-server-ci.yml` は `voice-report-intake` と（テスト用 BLAKE3 CLI）`blake3-hash` もビルド。`world-server/Dockerfile` は `voice-report-intake` を dev / build / release に、`blake3-hash` を dev にのみ配置。`test/test_helper.exs` が各バイナリを探索（無ければ `cargo build`）。
- **テスト**: `test/world/moderation/{sig_v4,clip_store,voice_report_port,issuance_windows}_test.exs`（AWS 公式 SigV4 例・Local / R2 スタブ・Port の有界解析・`VerifySlots`）、`test/world_web/controllers/voice_report_controller_test.exs`（201・詐称・改ざん・60 s 超・同 epoch 重なりなし・別 epoch 不使用・時刻外・ダイジェスト矛盾・欠番・チェックポイントなし・2 種の `session_pub`・413・429・409・部分失敗再試行・`verification_busy`・取得監査・クローズ・purge・削除再試行）。署名付きクリップは `test/support/voice_clip_helpers.ex` が純 Elixir で組み立てる（チェックポイントの digest のみ `blake3-hash` CLI）。Rust は `voice_report_intake` の単体テスト 13 件。

## 運用手順（審査・取得・削除）

1. **審査責任者**を任命し、取得を行う者（`--operator` の実名／チケット ID）を台帳に残す。`--operator` は自己申告であり、本人確認は運用側の責務。
2. **権限分離**: クリップ取得を行える主体（world 実行環境への入口）と、R2 の読取資格・バケット管理権限を持つ主体を分ける。world 実行用資格は書込／削除／取得に必要な最小権限のみ（一覧・他バケット・バケット設定の権限は不要）。取得は `fetch`（release は `rpc`）のみ。バケットの公開 URL・カスタムドメイン・public access は無効にする。
3. **本番確認（起動前）**: 隔離バケットが非公開・保存時暗号化（R2 既定の暗号化または KMS 相当）・最小権限であることを確認したうえで `WORLD_VOICE_REPORT_R2_ENCRYPTION_ACK=true` を設定する。転送は https のみ（http エンドポイントは起動拒否）。この仕組みは**運営からも復号不能な E2EE ではない**（検証のため world がクリップを読む）。
4. **アクセス監査**: `voice_report_access_logs` を定期レビューし、案件管理上の根拠のない取得がないことを確認する（本波は監査行の自動削除なし）。
5. **保存・削除の確認**: クローズ後（または保持期間 180 日超）に `voice_reports` 行とバケット内 `voice_reports/<uuid>.bin` が消えていること（`pending_delete` が返ったら次回 purge 後に再確認）、孤児オブジェクトが残っていないことを確認する。
6. 捜査機関への提出などの法的手続きは本 API の範囲外。
## 触ったファイル

- `protocol/src/voice_report_intake.rs` · `protocol/src/bin/voice_report_intake.rs` · `protocol/src/lib.rs` · `protocol/Cargo.toml`
- `world-server/lib/world/moderation/*`（`clip_store*` · `sig_v4` · `voice_report_{config,intake,port,verifier,purger}` · `issuance_windows` · `voice_reports` · `verify_slots`）· `lib/world/release.ex` · `lib/world/application.ex` · `lib/world/rate_limit.ex`
- `world-server/lib/world_web/{endpoint,router}.ex` · `plugs/{defer_voice_report_body,rate_limit}.ex` · `voice_report_body.ex` · `controllers/{voice_report,fallback}_controller.ex` · `lib/mix/tasks/world.voice_report.{fetch,close}.ex`
- `world-server/priv/repo/migrations/20261207010000_voice_reports.exs` · `config/{config,dev,runtime,test}.exs` · `Dockerfile` · `.env.prod.example` · `docker-compose.prod.yml`
- `.github/workflows/world-server-ci.yml` · `.gitignore`
- テスト: `test/test_helper.exs` · `test/support/voice_clip_helpers.ex` · `test/world/moderation/*` · `test/world_web/controllers/voice_report_controller_test.exs`
- 文書: [world-server.md](../../0_doc/architecture/world-server.md) · [trust-boundary.md](../../0_doc/architecture/trust-boundary.md) · [README.md](../README.md) · [Protection_of_Minors_in_Calling_Services.md](../Protection_of_Minors_in_Calling_Services.md)
## 後続

- [x0154](x0154-client-voice-report-ui-and-wan-e2e.md) クライアント通報 UI と WAN E2E

← [目次](../README.md) · [x0149](x0149-audio-wire-contract.md) · [x014c](x014c-world-connection-audit-log.md) · [親文書](../Protection_of_Minors_in_Calling_Services.md)
