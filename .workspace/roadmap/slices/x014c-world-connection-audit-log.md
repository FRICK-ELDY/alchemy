# x014c — 接続メタデータ監査ログと 90日自動パージ（`ConnectionAuditLog`）

> **ID:** `x014c` · **slug:** `world-connection-audit-log` · **status:** `planned` · **area:** `[world, docs]` · **depends_on:** `[x0146]`

体感 1 文: 通話の中身は残さず、入室資格の発行メタデータを通常90日で自動消去する。

根拠: [Protection_of_Minors_in_Calling_Services.md](../Protection_of_Minors_in_Calling_Services.md) Phase 3.3 · §5.1 候補1 · §5.6 · [x0146](x0146-world-content-rating-gate.md)

---

## 保証する / しない（本スライス）

| 保証する | 保証しない |
|:---|:---|
| Room Token 発行成功時に `user_id`, `room_id`, `room_jti`, `session_pub_spk`（`cnf.spk`）, `room_key_epoch`, `client_ip`, `client_port`（取得可能時）, `content_rating`, `cert_serial_or_fingerprint`（world で mTLS を同時発行した場合）, `allocated_at`, `expires_at` のみを記録する。記録に失敗した場合、資格情報を含む成功応答を返さない | 通話音声ペイロード・チャット本文の収集、実際の入退室・同席・聴取の証明、別プロセスが発行した証明書の fingerprint |
| `World.MtlsIssuer` が署名した短命クライアント証明書の SHA-256 フィンガープリント（またはシリアル）を返し、監査行に紐付ける | Cloudflare Tunnel 等リバースプロキシが転送しない場合のクライアント送信元 TCP ポートの厳密取得（不明時は `nil`） |
| `World.Audit.ConnectionLogPurger` GenServer（Oban 不使用・新規依存なし）が作成から 90日を経過したレコードを定期 `DELETE` する | 90日経過後の過去ログ復元・マルチノード間の厳密単一タイマー調整 |
| 通報（[x0153](x0153-world-voice-report-api.md)）には帰属検証に必要な項目（`user_id`, `room_id`, `room_jti`, `session_pub_spk`, `room_key_epoch`, 発行・失効時刻）だけを案件へ複写する。IP・ポート・証明書 fingerprint は通常の案件スナップショットに含めない | 通報に紐づかない接続メタデータの延長保存、個別の法的保全手続き |
| 同一ユーザー・同一部屋で Room Token 再発行（epoch 回転・TTL 更新）により `session_pub_spk` が変わる場合も行を分けて記録し、照会関数は時間窓に重なる**複数行**を返す | — |
| 後続 [x0153](x0153-world-voice-report-api.md) が `(user_id, room_id, session_pub_spk, room_key_epoch)` の発行実績・有効期間を host 非信頼で照会できるクエリ関数を提供する | Zenoh 上の実パケット送受信有無の記録 |

---

## Phase

| Phase | 内容 | 状態 |
|:---|:---|:---|
| 0 | Slice + 目次 | **done** |
| 1 | migration + `ConnectionAuditLog` + `MtlsIssuer` fingerprint + `/tokens` 記録 + 90日 Purger GenServer + テスト | planned |

## 完了条件

1. `POST /api/v1/rooms/:room_id/tokens` 成功時に監査レコードが 1 件作成され、失敗（401 / 403 / 422）時には作成されない。
2. テーブル定義・ログ出力のいずれにも音声データ・Room 鍵（`room_key`）・生 JWT・秘密鍵が含まれない。
3. 90日を超えたレコードが `ConnectionLogPurger` により削除され、90日以内のレコードは保持される単体テストが通る。
4. 新規 Hex 依存を追加していない。
5. 同一 `(user_id, room_id)` で `session_pub_spk` が異なる複数行が時間窓照会で全件返るテストが通る。
6. [trust-boundary.md](../../0_doc/architecture/trust-boundary.md) と [world-server.md](../../0_doc/architecture/world-server.md) に監査ログの保存項目・90日パージ・非保証を追記する。
7. 接続元は直接の接続情報または既存の信頼済み Proxy 境界で確認できる値のみを記録し、不確かな転送ヘッダー値を採用しない。保存失敗時に資格情報が応答に載らないことと、案件複写に IP・ポートが含まれないことをテストする。

## 後続

- [x0153](x0153-world-voice-report-api.md) 通報クリップの `session_pub` 送信者帰属検証

← [目次](../README.md) · [x0146](x0146-world-content-rating-gate.md) · [親文書](../Protection_of_Minors_in_Calling_Services.md)
