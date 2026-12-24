---
id: s-1114
slug: voice-load-release-and-loss-harness
status: done
area: [client, relay, ci]
surface: [desktop]
depends_on: [x0154]
---

# s-1114 — 音声負荷・遅延・損失の実測ハーネス強化（Release 計測・ロス/ジッタ注入・Frame 併走再現）

> 対応 Issue: [#1114](https://github.com/FRICK-ELDY/alchemy/issues/1114)  
> 親計画: [avatar-interaction-xr-voice-plan.md](../../memo/avatar-interaction-xr-voice-plan.md) · 参照: [performance-measurement-plan.md](../../memo/performance-measurement-plan.md) §2–§3 · [Protection_of_Minors_in_Calling_Services.md](../../Protection_of_Minors_in_Calling_Services.md) §6.2

**届ける結果（体感 1 文）:** 30 参加者・5 同時発話などの高負荷音声条件で、dev vs Release の差・パケットロス／ジッタ耐性・30Hz Frame 併走時の遅延悪化を再現可能に実測し、mouth-to-ear p95 ≤ 200 ms 達成に向けたボトルネックを確定できる。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `.scripts/smoke-voice-load-e2e.sh` と `client/voice-e2e-probe/` に Release ビルド計測モード（`--release`）と条件指定（参加者数・発話者数・継続時間）を追加し、dev ビルド由来の CPU 遅延と通信／ジッタ由来遅延を切り分けられるようにする | 公開音声（§6.4）のリリース承認判断そのもの、および既定 CI マージゲートへの長時間ベンチ強制組み込み |
| `client/voice-e2e-probe/` に決定論的シード付きの合成パケットロス（例: 0% / 2% / 5%）およびジッタ（例: 0 ms / 20 ms）注入、ならびに 30Hz Frame トラフィック併走モードを追加する | 実インターネット越しの WAN 計測や OS カーネル `tc netem` 必須依存（Windows / Linux 両環境で決定論的に動くアプリケーション境界注入を基本とする） |
| [performance-measurement-plan.md](../../memo/performance-measurement-plan.md) §2 準拠の構造化出力（送信数・到達数・再生数・`jitter_drops`・未到達数・p50/p95/p99/max、環境メタデータ）を JSON/CSV で生成し、ユーザー ID・JWT・秘密を一切出力しない | 本スライス単体での Opus コーデック変更や新規外部クレート追加 |

## 完了条件

1. `client/voice-e2e-probe/` に決定論的シード指定可能なロス率・ジッタ幅注入および Frame 30Hz 併走トラフィック発生オプションを実装し、ユニットテストでシード再現性・0% 注入時の無損失通過・構造化出力に秘密情報が含まれないことを確認する。
2. `.scripts/smoke-voice-load-e2e.sh`（および `.github/workflows/voice-load-e2e.yml` の手動 `workflow_dispatch` 入力）に `--release` ビルド切替・ロス／ジッタ・Frame 併走オプションと構造化レポート出力先を追加する。
3. 同一マシン条件で以下 4 ケースを実測し、結果を計測記録票として文書（本スライス末尾または `performance-measurement-plan.md` 参照先）に残す:
   - Case A: dev ビルド・ロス 0%・Frame なし（`x0154` ベースライン再現）
   - Case B: Release ビルド・ロス 0%・Frame なし
   - Case C: Release ビルド・ロス 2% / ジッタ 20 ms・Frame なし
   - Case D: Release ビルド・ロス 0%・Frame 30Hz 併走
4. 実測結果から `x0154` の p95 11,269 ms の主因（dev ビルド CPU 律速／リレー輻輳／ジッタバッファ／ソケット競合等）と、mouth-to-ear p95 ≤ 200 ms に向けた次手（必要なら最適化スライス提案）を明記する。
5. `cargo test -p voice-e2e-probe`・`cargo clippy -p voice-e2e-probe --all-targets -- -D warnings` が緑であり、必要に応じて [flows/voice-safety.md](../../../0_doc/architecture/current/flows/voice-safety.md) と [performance-measurement-plan.md](../../memo/performance-measurement-plan.md) を同期する。

## 主変更境界

- `client/voice-e2e-probe/`（決定論的ロス／ジッタ注入 `load/fault.rs`、Frame 併走 `load/frame_bg.rs`、構造化メトリクス出力 `load/report.rs`）
- `client/voice-bus/`（`test-support` 限定の送信フック `spawn_audio_bus_with_tx_hook` / `TxAction`）
- `.scripts/smoke-voice-load-e2e.sh`・`.scripts/smoke-compose-voice-load-e2e.sh`・`.github/workflows/voice-load-e2e.yml`
- `.workspace/roadmap/memo/performance-measurement-plan.md`・`.workspace/0_doc/architecture/current/flows/voice-safety.md`

---

## 計測記録票（`performance-measurement-plan.md` §2 準拠）

```text
測定日・タイムゾーン / 実施者の役割 / 試験 ID / 手順の版：
  2026-12-25 (UTC+9) / 実装担当 / s-1114-initial-4cases / smoke-voice-load-e2e.sh (s-1114)
知りたいこと・今回変えるもの：
  30 参加者・5 同時発話条件で (1) dev vs Release の遅延・CPU 差、(2) 決定論的ロス 2%・ジッタ 20 ms 注入時の挙動、(3) 30 Hz Frame (4 KiB, Room AEAD) 併走時の音声遅延悪化の有無を切り分ける。
事前に決めた判定条件・失敗や打切りの扱い：
  記録専用（閾値で失敗させない）。samples=0 または played=0（100% ロス除く）は失敗扱い。
対象：
  ブランチ feat/s-1114 / Client (voice-e2e-probe) dev および release / Compose hermetic + WAN mTLS + load overlay (zenohd + auth + world + assets)
環境：
  Windows 11 (x86_64) / AMD Ryzen 9 7950X (16 cores, 32 logical threads) / RAM 64 GB / Docker Desktop 29.8.2 (ローカル loopback 127.0.0.1 経由の mTLS zenohd)
XR：
  対象外（ヘッドレス `NullAudioBackend` 合成入力）
構成：
  1 台（プローブ + Compose 同居）/ 合成 30 参加者・同時発話 5 / ローカル mTLS Relay / 合成ロス・ジッタはアプリ境界注入（seed=1114）
シーン：
  対象外（音声専用 + Case D のみ 4 KiB 合成 Frame を 30 Hz で host→30 guest へ AEAD 配信・復号）
計器と版・単位・開始/終了イベント・暖機・測定窓・繰返し・集計法：
  voice-e2e-probe (VOICE_E2E_MODE=load) / 共有壁時計 `AudioFrame.timestamp_ms` → `VoiceEnv::on_frame_played` (ms) / 暖機 3 s・測定窓 20 s・各 1 回 / 分位点は nearest-rank 切り上げ法（§1.2）
```

### 4 ケース実測結果（30 参加者 / 5 発話 / 測定窓 20 s / seed=1114）

| ケース | ビルド | ロス / ジッタ | Frame 併走 | sent | tx_inj_drops | expected_rx | received | played | jitter_drops | undelivered | p50 (ms) | p95 (ms) | p99 (ms) | max (ms) | >200 ms | recv KiB/s /rx | verify CPU /rx |
|:---|:---|:---|:---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| **Case A** | `debug` | 0% / 0 ms | なし | 2,097 | 0 | 60,813 | 57,320 | 25,257 | 32,063 | 3,493 | **1,097** | **2,120** | **2,183** | 2,244 | 16,825 | 16.7 | **82.4%** |
| **Case B** | `release` | 0% / 0 ms | なし | 4,416 | 0 | 128,064 | 127,915 | 98,042 | 29,873 | 149 | **1** | **2** | **2** | 20 | **0** | 37.2 | **1.0%** |
| **Case C** | `release` | 2% / 20 ms | なし | 4,925 | 82 | 142,825 | 140,385 | 100,763 | 39,622 | 2,440 | **18** | **22** | **30** | 38 | **0** | 40.9 | **1.1%** |
| **Case D** | `release` | 0% / 0 ms | **30 Hz (4 KiB)** | 4,318 | 0 | 125,222 | 125,099 | 93,652 | 31,447 | 123 | **1** | **2** | **3** | 21 | **0** | 36.4 | **1.0%** |

- Case D の Frame 併走実績: `frame_tx_count = 600`（30 Hz × 20 s）、`frame_rx_count = 17,998` / 期待 18,000（99.99% が全 30 参加者へ到達し `AeadKind::Frame` 復号完了）。
- Case C の注入実績: `injected_tx_drops = 82` / `sent_frames = 4,925`（実測ロス率 1.66%）、理論未到達 `82 × 29 = 2,378` に対し実測 `undelivered = 2,440`（1.71%）。

### 主因の確定（`x0154` p95 = 11,269 ms）

**主因は dev（未最適化）ビルドにおける Ed25519 署名検証（`ed25519-dalek` / `curve25519-dalek`）の CPU 律速である。**

- 同一マシン・同一負荷で `debug`（Case A）から `release`（Case B）へ切り替えるだけで、受信パイプライン 1 本あたりの Ed25519 検証 CPU は **82.4% → 1.0%**（約 82 倍高速化）、send→mixer p95 は **2,120 ms → 2 ms**（約 1,060 倍改善）、200 ms 超過サンプルは **16,825 件 → 0 件** となった。
- `x0154` の共有ランナー（2〜4 vCPU）では `debug` ビルドの検証コスト（117% CPU /rx 相当）で 30 本の受信スレッドが飽和し、`RingChannel` と TCP 受信バッファにフレームが滞留した結果、p95 が 11,269 ms まで膨張していた。
- Release ビルドでは 30 参加者・5 同時発話に **ロス 2% / ジッタ 20 ms**（Case C: p95 = 22 ms, max = 38 ms）や **30 Hz Frame 併走**（Case D: p95 = 2 ms, p99 = 3 ms）を重ねても、send→mixer 遅延は §6.2 目標（mouth-to-ear p95 ≤ 200 ms）に対して十分な余裕がある。

### mouth-to-ear p95 ≤ 200 ms に向けた次手（最適化・検証スライス提案）

本実測で新たに観測された 2 点と、合成計測の範囲外（実デバイス・実 WAN）を次のスライス候補とする:

1. **無損失環境での `jitter_drops`（約 23%）の原因切り分けとジッタバッファ調整（推奨次手）**:
   - Case B（Release・ロス 0%）でも `jitter_drops = 29,873` / `received = 127,915`（約 23.4%）が発生している。送信側 20 ms スリープ（Windows タイマー分解能 ~15.6 ms）と受信側 20 ms ミキサティックの位相ドリフト／ジッタバッファ深さ（`alchemy-audio-core`）の影響を切り分け、定常時のドロップ率を 1% 未満に抑える。
2. **高並列接続時の `Relay routers_zid empty` 瞬断ミュート調査**:
   - Case A / B / D で、30 セッション同時接続中に `RelayWatch` が一瞬 `routers_zid()` 空を検知して一部スピーカーをミュートし、`sent_frames` が理論値 5,000（5 × 50 fps × 20 s）より低い 4,318〜4,416 に留まった。§6.4 の「切断後の自動復帰禁止」を保ったまま、単発ティックの誤検知（Zenoh メタデータ更新瞬断）に対する連続確認回数の妥当性を検証する。
3. **実機 2 台・実 WAN での mouth-to-ear 実測（`performance-measurement-plan.md` §3.3 (3)）**:
   - 本ハーネスは send→mixer 遅延（共有壁時計）のみであり、マイク入力バッファ・Opus エンコード/デコード・スピーカー出力バッファ・実 WAN RTT は含まない。別機 2 台＋実デバイスでローカル処理 ≤ 60 ms および mouth-to-ear p95 ≤ 200 ms を確認する。

← [親計画](../../memo/avatar-interaction-xr-voice-plan.md) · [目次](../../README.md)
