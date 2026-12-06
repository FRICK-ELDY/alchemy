# x0150 — 音声デバイス I/O と Opus コーデック境界（人間依存承認ゲート）

> **ID:** `x0150` · **slug:** `client-audio-io-opus-backend` · **status:** `planned` · **area:** `[client, docs]` · **depends_on:** `[x014e]`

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
| 2 | `audio-io` バックエンド + Opus 往復テスト + `NullAudioBackend` フォールバック + `cargo deny check` | planned |

## 完了条件

1. 追加する全クレートが人間に承認され、`client/Cargo.toml` に `# Human-approved (YYYY-MM-DD): ...` コメントと `client/deny.toml` 整合が入っている。
2. `client/app` と DSP コアの `#![forbid(unsafe_code)]` が維持されている。
3. 20ms PCM サンプル列の Opus エンコード → デコード往復テストと、不正／破損ペイロード入力時にパニックせず `Err` を返すテストが通る。
4. オーディオデバイスが存在しない環境で `NullAudioBackend` へフォールバックし、ヘッドレス起動が失敗しない。
5. 合成ストリームで、FEC が間に合う単発欠落・間に合わない欠落・連続欠落・DTX を区別し、補間・無音化が再生期限内に終わる。リサンプルによる時刻ずれと入出力キューの上限も確認する。
6. キャプチャから再生までのローカル処理遅延（デバイスバッファ＋エンコード＋デコード）を計測する計器があり、目標 `≤ 60ms`（WAN 往路を除く）を記録する。
7. ループバックテストの音がネットワーク送信・通報リングに入らず、デバイス切替・権限拒否・抜き差しの後にマイクが勝手に送信を再開しないことを確認する。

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
