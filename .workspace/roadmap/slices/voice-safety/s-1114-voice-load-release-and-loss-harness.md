---
id: s-1114
slug: voice-load-release-and-loss-harness
status: planned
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

- `client/voice-e2e-probe/`（決定論的ロス／ジッタ注入、Frame 併走モード、構造化メトリクス出力）
- `.scripts/smoke-voice-load-e2e.sh`・`.github/workflows/voice-load-e2e.yml`
- `.workspace/roadmap/memo/performance-measurement-plan.md`・`.workspace/0_doc/architecture/current/flows/voice-safety.md`

← [親計画](../../memo/avatar-interaction-xr-voice-plan.md) · [目次](../../README.md)
