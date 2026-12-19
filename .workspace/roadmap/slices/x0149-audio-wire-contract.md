---
id: x0149
slug: audio-wire-contract
status: done
---

# x0149 — 音声ワイヤ契約と送信者 Ed25519 署名（AudioFrame / Presence spk）

> **ID:** `x0149` · **slug:** `audio-wire-contract` · **status:** `done` · **area:** `[protocol, docs]` · **depends_on:** `[x0144]`

体感 1 文: 暗号化・送信者署名付きの音声フレーム型と Zenoh 音声キー式がワイヤ契約に固定される。

根拠: [Protection_of_Minors_in_Calling_Services.md](../Protection_of_Minors_in_Calling_Services.md) Phase 1.2 · §5.1 候補1 · [x0144](x0144-zoning-wire-enums.md)

---

## 保証する / しない（本スライス）

| 保証する | 保証しない |
|:---|:---|
| `protocol/proto/audio.proto` に `AudioCodec`、ワイヤ上の `AudioFrame`（`seq`, `capture_tick`, `timestamp_ms`, `codec`, `payload`, `sig`）、1秒周期の `AudioCheckpoint`、および通報提出コンテナ `VoiceReportClip` を定義する | 実音声キャプチャ・Opus エンコード／デコード実行 |
| `room_id` / `sender_sub` / `session_pub` / 鍵 `epoch` は**署名対象に含めるが音声フレームのワイヤには載せない**。受信側はセッション設定・キー式・検証済み鍵マップ・AEAD 開封結果で再構成し、`VoiceReportClip` にはルームおよび `(sender_sub, session_pub, epoch)` ごとの区分に記録する | 再構成可能フィールドの毎フレーム重複送信 |
| `PresenceAssignment` に `bytes session_pub = 3` を追加し、`PROTOCOL_PIN` を更新する | `host-server` / `client` の `PresenceAssignment.session_pub` 本配線（[x014d](x014d-relay-audio-acl-and-presence-spk.md)） |
| `AeadKind::Audio`（Room 鍵 XChaCha20Poly1305・AAD 種別分離）と `WireClass::Audio`（小サイズ DoS 上限）を追加し、音声経路用に呼び出し側の再利用バッファへ書き込む seal / open（毎フレームの `Vec` 新規確保なし）を提供する | `zenohd` WAN ACL の `…/audio/*` 許可（[x014d](x014d-relay-audio-acl-and-presence-spk.md)） |
| Protobuf 再エンコード不要なドメイン分離カノニカルバイト列（`alchemy/audio/v1\|…`）に対する `sign_audio_frame` / `verify_audio_frame`（ホットパス無クローン）を提供する | `world-server` 側の通報 HTTP 受付・DB 照合（[x0153](x0153-world-voice-report-api.md)） |
| `AudioCheckpoint`（`alchemy/audio-ckpt/v1\|…`）: 同じ署名コンテキストで、約 1 秒ごとに当該区間の開始・終了 `seq`、フレーム数、`seq` 順の署名対象フレーム列の BLAKE3 ダイジェストを署名する。音声と同じキー式上でフレームと区別できるエンベロープと種別ごとのサイズ上限を定める。全フレームが揃った区間だけ照合可能とする | 欠落原因や、チェックポイントの未着・省略、クリップ端の省略、会話全体の完全性の証明 |
| `audio_key(room_id, wire_cap, sender_sub)` / `audio_wildcard_key(room_id, wire_cap)` と、キー式末尾セグメントから `sender_sub` を取り出す検証ヘルパを提供する | `wire_cap` トピック名の秘匿（機密性は Room 鍵 AEAD）。キー式セグメント自体の真正性（`zenohd` ACL は CN 単位のため任意 guest が任意 `…/audio/{sub}` へ put 可能。真正性は署名で担保） |

---

## 連番と発話時刻

- ストリームは `(room_id, epoch, sender_sub, session_pub)` で識別し、同じ組で連番をリセットしない。再接続で送信状態を失った場合は新しいセッション署名鍵を登録し、受信側で鍵の切替を確認してから再開する。同一鍵・同一 epoch の Token 更新では連番を維持する。
- `seq` は送信経路へ渡す音声フレームごとの単調連番（送信キューでの破棄も受信側では欠番になり得る）。別に、20 ms ごとに進むストリーム内の単調な `capture_tick` を署名付きで伝える。DTX は `seq` を消費しないが `capture_tick` は進む。受信側は連続する `seq` 間の時刻飛びを無発話区間として扱い、欠番を際限なく補間しない。`timestamp_ms` は送信者申告の壁時計で、再生期限・受信保持期間の基準にしない。
- チェックポイントは音声フレームを含む区間だけ送る。DTX 中の空区間では送信せず、遅れたチェックポイントを待って再生を止めない。
- ドメイン分離に加え、可変長フィールドの長さ、整数幅・バイト順、フレーム／チェックポイントの区別を固定する。フレームには `seq`・`capture_tick`・`timestamp_ms`・`codec`・`payload` を含めて署名する。Rust と OTP で同じ生バイト列のテストベクタを共有する。

## Phase

| Phase | 内容 | 状態 |
|:---|:---|:---|
| 0 | Slice + 目次 | **done** |
| 1 | `audio.proto` / `presence.proto` + AEAD / decode_limits / Ed25519 署名 / キー式 + 単体テスト（`PROTOCOL_PIN` = `alchemy-protocol/0.27.0-x0149`；テストベクタ `protocol/testdata/audio/`） | **done** |

## 完了条件

1. `AudioFrame` / `VoiceReportClip` / `AudioCodec` と `PresenceAssignment.session_pub` がビルド・往復テストを通る。
2. `AeadKind::Audio` が他種別（`Frame` / `Input` 等）の AAD と相互に復号拒否される。
3. `sign_audio_frame` / `verify_audio_frame` のカノニカル署名ベクタが固定され、改ざん（`sender_sub` / `room_id` / `seq` / `payload` 等）で検証失敗する（Elixir `:crypto.verify(:eddsa, :none, …)` と共有可能なテストベクタを含む）。
4. `WireClass::Audio` の pre/post decode 上限テストと `audio_key` セグメント検証テストが通る。
5. `PROTOCOL_PIN` 更新に伴う既存ワークスペースのコンパイル整合が保たれる。
6. ワイヤ上の `AudioFrame` に `room_id` / `sender_sub` / `session_pub` が含まれず、24kbps・20ms Opus 時の 1 フレームあたりオーバーヘッド（AEAD 40B ＋ `sig` 64B ＋ protobuf タグ）がテストで上限固定される。
7. `AudioCheckpoint` のテストベクタで、全数一致・全数あるのにダイジェスト不一致・欠落あり・チェックポイントなしを区別できる。epoch を変えると署名が無効になり、DTX をまたぐ連続 `seq` と、実際の欠番を区別できる。
8. 容量固定バッファで seal / open の往復を確認し、別途アロケーション計測でウォームアップ後のホットパスに毎フレームのヒープ確保がないことを確認する。

## 後続

- [x014d](x014d-relay-audio-acl-and-presence-spk.md) `zenohd` 音声 ACL + `PresenceAssignment.session_pub` 配信
- [x014f](x014f-client-voice-ring-buffer.md) クライアント 60秒オンメモリリングバッファ
- [x0153](x0153-world-voice-report-api.md) `world-server` 音声通報受付 API

← [目次](../README.md) · [x0144](x0144-zoning-wire-enums.md) · [親文書](../Protection_of_Minors_in_Calling_Services.md)
