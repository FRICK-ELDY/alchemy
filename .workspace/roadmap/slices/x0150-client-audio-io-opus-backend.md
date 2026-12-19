---
id: x0150
slug: client-audio-io-opus-backend
status: done
---

# x0150 — 音声デバイス I/O と Opus コーデック境界（人間依存承認ゲート）

> **ID:** `x0150` · **slug:** `client-audio-io-opus-backend` · **status:** `done` · **area:** `[client, docs]` · **depends_on:** `[x014e]`

体感 1 文: マイク入力・スピーカー出力と 48kHz 20ms Opus 変換が抽象境界に閉じ、ヘッドレス環境でも安全に無音フォールバックする。

根拠: [Protection_of_Minors_in_Calling_Services.md](../Protection_of_Minors_in_Calling_Services.md) §4 ガードレール · Phase 5.1 · [x014e](x014e-client-audio-dsp-safety-core.md)

---

## 保証する / しない（本スライス）

| 保証する | 保証しない |
|:---|:---|
| 承認済みの `cpal` / `opus` は下記の範囲で使い、追加の新規依存は Guardrails に従う | 人間の未承認での外部クレート追加 |
| FFI クレートが選ばれる場合でも専用クレート `client/audio-io` に隔離し、`client/app` および `client/audio-core` の `#![forbid(unsafe_code)]` を維持する | Bluetooth HFP/A2DP プロファイル自動切替・高度な室内音響 AEC |
| 48kHz mono 20ms（960 サンプル）単位のキャプチャ／再生・Opus エンコード／デコード抽象を提供し、ミュート中および VAD 非発話区間（[x014e](x014e-client-audio-dsp-safety-core.md)）のエンコードを行わない（DTX） | Zenoh ネットワーク送受信配線（[x0151](x0151-client-zenoh-voice-bus-and-fast-mute.md)） |
| Opus の PLC と in-band FEC を [x014e](x014e-client-audio-dsp-safety-core.md) の隠蔽境界に接続する。FEC は後続パケットが再生締切までに到着し、利用可能なときだけ使う。それ以外は上限付き PLC、次いでフェード無音化とする | FEC のために再生期限を延長すること、連続大量欠落時の音質 |
| 入出力デバイスの列挙・選択・ホットプラグ追従と、マイクテスト（自分の声のローカルループバック）用の API を提供する | OS 既定デバイス変更への完全追従（プラットフォーム依存） |
| 実時間オーディオコールバックとデコード／ネットワーク側の受け渡しを、事前確保の単一生産者・単一消費者リング（ロック・ヒープ確保なし）で行う | — |
| マイク・スピーカー非搭載環境（CI・コンテナ・`xr-emulator`・OS 権限拒否）でクラッシュせず動作する `NullAudioBackend` フォールバックを同梱する | マルチチャンネルサラウンド出力 |
| 実デバイスのレート・チャンネル構成と 48kHz mono の Opus 入力、空間ミックス後のステレオ出力を境界で変換する。デバイスの再オープン／消失・権限拒否は UI に区別して返し、マイク入力の取得先が変わった際は送信を再承認まで停止する | 未確認デバイスへの自動送信復帰 |

---

## Phase

| Phase | 内容 | 状態 |
|:---|:---|:---|
| 0 | Slice + 目次 | **done** |
| 1 | 人間による依存クレート承認（Guardrails） | **done**（2026-12-06） |
| 2 | `audio-io` バックエンド + Opus 往復テスト + `NullAudioBackend` フォールバック + `cargo deny check`。実装: `client/audio-io`（`alchemy-audio-io`、`forbid(unsafe_code)`） | **done** |

## 完了条件

1. 追加する全クレートが人間に承認され、`client/Cargo.toml` に `# Human-approved (YYYY-MM-DD): ...` コメントと `client/deny.toml` 整合が入っている。
2. `client/app` と DSP コアの `#![forbid(unsafe_code)]` が維持されている。
3. 20ms PCM サンプル列の Opus エンコード → デコード往復テストと、不正／破損ペイロード入力時にパニックせず `Err` を返すテストが通る。
4. オーディオデバイスが存在しない環境で `NullAudioBackend` へフォールバックし、ヘッドレス起動が失敗しない。
5. 合成ストリームで、FEC が間に合う単発欠落・間に合わない欠落・連続欠落・DTX を区別し、補間・無音化が再生期限内に終わる。リサンプルによる時刻ずれと入出力キューの上限も確認する。
6. キャプチャから再生までのローカル処理遅延（デバイスバッファ＋エンコード＋デコード）を計測する計器があり、目標 `≤ 60ms`（WAN 往路を除く）を記録する。
7. ループバックテストの音がネットワーク送信・通報リングに入らず、デバイス切替・権限拒否・抜き差しの後にマイクが勝手に送信を再開しないことを確認する。

## 実装メモ（Phase 2）

- **置き場所**: `client/audio-io`（MPL-2.0）。`cpal` / `opus` はここだけが直接依存し、`client/app` と `alchemy-audio-core` は変更なし（`audio-core` にはジッタバッファの再生位置を読む `JitterBuffer::next_playout_tick` / `floor_tick` の読み取り専用アクセサと、`SendPreprocessor::end_speech` / `reset`（VAD ハングオーバー・ノイズフロア／AGC の破棄）を足しただけ）。`opus` は安全ラッパなので `forbid(unsafe_code)` のまま（CI の forbid 検査対象に追加済み）。
- **境界**: `AudioBackend` トレイトの向こうに OS を隠し、キャプチャは 48 kHz mono、再生は 48 kHz ステレオ（インターリーブ）の事前確保 SPSC リング（`AtomicU32` スロットのみ・ロックなし）で受け渡す。レート・チャンネル変換（線形補間）はバックエンドのコールバック内で行い、確保しない。`cpal` が 48 kHz を提供するときは変換しない。
- **コーデック**: `opus::Encoder`（VoIP・VBR・24 kbps・in-band FEC・Opus 内蔵 DTX は無効＝x014e の VAD で止める）。デコードは PCM 長・空ペイロード・`MAX_AUDIO_PAYLOAD_BYTES`・「ちょうど 20 ms 1 フレーム」を libopus 到達前に検証し、不正／破損入力は `Err`（バイト反転・切り詰め・乱数列のテストあり）。
- **FEC / PLC / DTX**（`PeerReceiver`）: 後続パケットが**再生位置より前**に届き、`seq`・`capture_tick` の欠落がちょうど 1 のときだけ FEC で復元して `tick-1` に積む（再生期限は延ばさない）。それ以外は x014e の `ConcealSource` 経由で上限付き PLC → フェード → 無音。`seq` が連続し `capture_tick` だけ飛ぶのは DTX 無音（補間しない）。デコーダが順序を要求するため、`seq` が戻るパケットはデコード前に拒否する（FEC で復元され得る）。FEC は後続パケットに LBRR（in-band 冗長）が**実在する**ときだけ使い（`OpusDecoder::has_inband_fec`、libopus `opus_packet_has_lbrr` と同じビット判定）、無いときは libopus の PLC を「復元」と偽らず上限付き PLC／フェードに任せる（`FecOutcome::SkippedNoRedundancy`）。`on_packet` は all-or-nothing（本体のデコードが失敗したら FEC フレームも積まない）。`flush`（ミュート／ブロック）はパケット系譜とデコーダ履歴も忘れ、捨てたフレームが FEC で復活しない。直前が CELT-only のフレームだった場合と、フレーム長が 1 バイト以下（libopus が喪失扱いで PLC する）の場合も FEC 扱いにしない。1 パケット 1 フレーム（20 ms）のみ受理し、複数フレーム合計 960 サンプルのパケットは拒否する。
- **ゲート**: `TransmitGate` は初期状態で閉。入力デバイス選択・再オープン・消失・権限拒否・OS ルート変更で閉じ、`VoiceIo::approve_transmit`（入力ストリームが有効なときだけ成功。ヘッドレスは常に拒否）以外では開かない。`select_input` は新ストリームを開く**前**に閉じる。非同期の障害（消失・権限拒否・ルート変更）は毎フレームの `process_capture` が軽量な `poll_faults` で先に取り込み、`service()`（約 1 Hz・ホットプラグ列挙を含む）を待たずにゲートを閉じる。承認・マイクテスト切替・ミュート解除・ルート変更ではキャプチャ滞留を破棄し、閉状態／テスト／ミュート中に録った音声が後から送られない。ストリームごとに別フラグを持ち、古いストリームのエラーが新ストリームを巻き込まない。同じ切断点で `VoiceSender` も発話区間を終える（VAD ハングオーバー・Opus の先読みサンプル／LBRR 履歴をリセット。`seq` / `capture_tick` は継続）ため、ミュート直前や旧マイクの音声が復帰後のパケットに混ざらない。デバイス消失は列挙を 2 回連続で見失ったときだけ確定し、コールバック経由の障害と二重に報告しない。
- **マイクテスト**: `VoiceIo::set_mic_test` はローカル再生キューにだけ書き（リミッター経由）、`VoiceSender` は mute／マイクテスト／ゲート閉のフレームを解析もコピーもせず `Suppressed` で返すため、エンコーダ（＝ネットワーク送信・通報リングへの入力）に届かない。
- **フォールバック**: 両方向とも開けないときだけ `NullAudioBackend` へ切り替え `OpenReport::fell_back_from` で通知。片方向のみ失敗（例: マイク権限拒否・スピーカー可）は方向別に `DeviceFault`（`PermissionDenied` / `NotFound` / `Lost` / `Busy` …）で返す。フォールバック時も `OpenReport::preferred_input/preferred_output` に本来のバックエンドの失敗理由を残し、`VoiceIo::switch_backend` で実バックエンドを再試行できる（ゲートは初期の閉に戻る）。
- **キュー上限**: キャプチャは `capture_backlog_frames`（既定 3）を超える古い音声を捨て、再生は `playback_queue_frames`（既定 4）を超えると新フレームを捨てる（どちらも計数）。古いマイク音声は遅れて再生されない。
- **遅延計器**: `LatencyReport::compose`（デバイスバッファ［cpal のタイムスタンプ差］＋リング滞留＋20 ms パケット化＋エンコード／デコード実測）。目標 `≤ 60 ms`（`TARGET_LOCAL_LATENCY_MS`）。ヘッドレス経路の実測は `total_avg_ms ≈ 20.3`（デバイス 0 ms・エンコード ≈ 0.26 ms・デコード ≈ 0.04 ms、`tests/pipeline.rs` の出力）。実機のデバイスバッファは `CpalBackend` が 10 ms を要求するが、ドライバ依存でこの数値は実機では未計測。
- **CI**: `rust-ci.yml` の apt に `cmake` / `build-essential` / `libasound2-dev` を追加。ローカル Windows では VS Build Tools 同梱の `cmake` を PATH に通し、`CARGO_TARGET_DIR` を `%TEMP%` 以外にする（MSBuild が一時ディレクトリを拒否するため）。
- **保証しない（再掲）**: ネットワーク送受信（x0151）・UI（x0152）、実機での 60 ms 達成、デフォルトデバイス変更への全プラットフォーム追従、リサンプルの折り返し雑音抑制、`cpal` ストリームの `Send`。

## 承認済み依存（Phase 1 · 2026-12-06）

| クレート | ライセンス | 用途 | 備考 |
|:---|:---|:---|:---|
| `cpal = "0.18"` | Apache-2.0 | OS 音声デバイス入出力（Windows は WASAPI） | Linux ビルドに `libasound2-dev` が必要 |
| `opus = "0.4"`（→ `opusic-sys` 0.7） | MIT/Apache-2.0（`opusic-sys`・同梱 libopus は BSD-3-Clause） | Opus エンコード／デコード、PLC・in-band FEC・DTX | 既定 `bundled` で libopus を cmake ビルド。CI とローカルに cmake ＋ C コンパイラが必要 |

- 選定理由: 音声デコーダは同室の任意参加者から届く信頼できないパケットを解読する攻撃面であり、長期の fuzz 実績がある本家 libopus を優先した。純 Rust 実装（`opus1` 0.3 / `opus-pure` 0.2）は C ビルド不要だが実績が浅く、内部に `unsafe` を多数含むため見送り（実績が積まれた時点で再評価）。
- `client/Cargo.toml` の `[workspace.dependencies]` に承認コメント付きで登録済み。利用は `client/audio-io` に限り、`client/app` と DSP コアからは直接依存しない。
- Phase 2 着手時に CI ワークフローへ cmake と `libasound2-dev` を追加する。

## 後続

- [x0151](x0151-client-zenoh-voice-bus-and-fast-mute.md) Zenoh 音声送受信バスと Fast Discard

← [目次](../README.md) · [x014e](x014e-client-audio-dsp-safety-core.md) · [親文書](../Protection_of_Minors_in_Calling_Services.md)
