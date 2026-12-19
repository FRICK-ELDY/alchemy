---
id: x0151
slug: client-zenoh-voice-bus-and-fast-mute
status: done
---

# x0151 — Zenoh 音声送受信バスと即時ローカルミュート（Fast Discard）

> **ID:** `x0151` · **slug:** `client-zenoh-voice-bus-and-fast-mute` · **status:** `done` · **area:** `[client, zenoh, docs]` · **depends_on:** `[x014b, x014d, x014e, x014f, x0150]`

体感 1 文: Relay 経由で会話でき、相手をミュートすると受信とアプリ内の待機音が止まる。

根拠: [Protection_of_Minors_in_Calling_Services.md](../Protection_of_Minors_in_Calling_Services.md) Phase 3.2 · Phase 5.1 · Phase 5.2 · [x014b](x014b-world-voice-p2p-gate.md) · [x014d](x014d-relay-audio-acl-and-presence-spk.md) · [x014e](x014e-client-audio-dsp-safety-core.md) · [x014f](x014f-client-voice-ring-buffer.md) · [x0150](x0150-client-audio-io-opus-backend.md)

---

## 保証する / しない（本スライス）

| 保証する | 保証しない |
|:---|:---|
| `client/app/src/bus/audio.rs` と `room.rs` に Zenoh 音声 Pub/Sub スレッド（既存 `bus::*` と同じ `WeakSession` 規約）を配線し、Leave / `close_zenoh` で確実に停止させる | ダイレクト P2P トランスポート（`allow_p2p == false` により常時 Relay セッション固定） |
| 送信時: マイクアンミュート中のみ 20ms Opus フレームに `session_key` で Ed25519 署名し、Room 鍵 AEAD（`AeadKind::Audio`）で暗号化して `…/audio/{local_sub}` へ `CongestionControl::Drop` で publish する | 欠落フレームの再送保証（低遅延リアルタイム優先） |
| 受信時: キー式末尾セグメントの `sub` がローカルミュート／ブロック集合に含まれれば、AEAD 開封前に **Fast Discard**（Opus デコード・DSP・リングバッファ投入前に即破棄）する | サーバー側恒久ブロックリストとの同期（ローカル永続ブロックは [x0152](x0152-client-personal-space-and-voice-ui.md)） |
| キー式セグメントは CN 単位 ACL のため偽装可能であることを前提に、署名検証は**キー式セグメントの `sub` に対応する `session_pub`** で行う。他人のセグメントで自分の鍵で署名したフレームは検証失敗で破棄され、ミュート済みユーザーが別人のキー式を使ってミュートをすり抜けることはできない | 実際に同室ピアの `session_pub` を盗用した送信（Ed25519 秘密鍵の漏洩は非保証） |
| 非ミュート相手は暗号文サイズ検査 → 音声専用 AEAD 開封 → デコード上限・既知ピアの確認 → Ed25519・開封 epoch の検証 → 有界の連番リプレイ窓・再生期限 → 検証済み `sub` での可聴判定、を通過したものだけを再生経路へ渡す。並べ替えは再生期限内のみ許容し、連番状態の更新は署名検証後に行う | 音声設定 UI、ネットワークからの未着と送信者の無音の即時識別 |
| 送信は DTX（VAD 非発話区間は publish しない）を必須とし、受信 Ed25519 検証コストを「同時発話者数」に比例させる | 全員が常時発話する状況での CPU 上限（負荷 E2E で計測・記録のみ） |
| 音声は空間バスの新旧鍵 dual-open を転用しない。キック・昇格等による世代変更を検知したら送受信と待機音を止め、新しい入室資格・鍵・ピア鍵対応を確定してから新世代のみで再開する | 検知前の端末の即時停止、既発行資格の即時失効、部屋外ボイスチャット。公開時の要件は [親文書 §6.4](../Protection_of_Minors_in_Calling_Services.md#64-公開音声の判定条件) |
| ローカルミュート／ブロック／可聴範囲の変更は受信時の照合だけでなく最終ミックスにも通す。対象ピアのジッターバッファ・未再生 PCM・対象を分離できないアプリ内の混合済みブロックは無効化する | OS へ引き渡し済みのサンプルの取り消し |

---

## Phase

| Phase | 内容 | 状態 |
|:---|:---|:---|
| 0 | Slice + 目次 | **done** |
| 1 | `bus::audio` 送受信 + Fast Discard + 署名検証ゲート + ローカル2クライアント疎通・偽署名破棄テスト | **done** |

## 完了条件

1. ローカル Zenoh セッション上で Client A → Client B の暗号化・署名付き `AudioFrame` 送受信と DSP 再生パイプライン疎通テストが通る。
2. `PresenceAssignment.session_pub` と一致しない公開鍵や不正署名、他人の `sender_sub` を名乗るフレームがデコード前に破棄され、リングバッファにも入らない。
3. ミュート更新後、受信・デコード・最終ミックスが並行していても待機音が再生されず、新規フレームがリングへ入らない。短時間で解除しても古い待機音が復活しない。
4. ミュート済みユーザー M が非ミュートユーザー X のキー式 `…/audio/{X}` へ M 自身の鍵で署名したフレームを送ったとき、署名検証で破棄され再生もリングバッファ投入もされない（すり抜け否定テスト）。
5. 受信ホットパス（AEAD 開封・署名検証・デコード投入）が再利用バッファで動作し、毎フレームのヒープ確保をしない。
6. Leave 時に音声スレッドが終了し、`VoiceClipRingBuffer` がクリアされる。
7. [trust-boundary.md](../../0_doc/architecture/trust-boundary.md) と [client.md](../../0_doc/architecture/client.md) にクライアント音声検証ゲートと Fast Discard を追記する。
8. ピア単位とルーム全体の受信キュー・検証 CPU 予算を設け、超過時は古い音声を優先して落とし、空間同期やオーディオコールバックを待たせない。連続した拒否は集計し、個々の音声や URL をログに出さない。
9. 再接続・世代切替・離脱で未送信の音声を破棄する。旧 epoch 許容中の空間データを維持しても音声に転用せず、遅れた旧ストリームや署名済み重複で音声・通報リングが復活しない。

## 後続

- [x0152](x0152-client-personal-space-and-voice-ui.md) パーソナルスペース描画連動・音声／ミュート Dash UI

← [目次](../README.md) · [x014d](x014d-relay-audio-acl-and-presence-spk.md) · [x0150](x0150-client-audio-io-opus-backend.md) · [親文書](../Protection_of_Minors_in_Calling_Services.md)
