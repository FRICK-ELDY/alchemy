# x0153 — 当事者録音クリップ通報受付 API と送信者帰属検証・隔離保存

> **ID:** `x0153` · **slug:** `world-voice-report-api` · **status:** `planned` · **area:** `[world, protocol, docs]` · **depends_on:** `[x0149, x014c]`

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
| 1 | `ClipStore` + `voice_reports` migration + Ed25519 / `ConnectionAuditLog` 帰属検証 + `POST /api/v1/moderation/voice_reports` + 肯定／否定系テスト | planned |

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

## 後続

- [x0154](x0154-client-voice-report-ui-and-wan-e2e.md) クライアント通報 UI と WAN E2E

← [目次](../README.md) · [x0149](x0149-audio-wire-contract.md) · [x014c](x014c-world-connection-audit-log.md) · [親文書](../Protection_of_Minors_in_Calling_Services.md)
