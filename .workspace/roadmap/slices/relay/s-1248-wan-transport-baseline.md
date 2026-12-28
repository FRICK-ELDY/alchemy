---
id: s-1248
slug: wan-transport-baseline
status: planned
area: [relay, host, client, ci]
surface: [desktop]
depends_on: [s-1114]
---

# s-1248 — 音声・入力・空間同期を同時に測れる WAN 比較基盤を作る

> 対応 Issue: [#1248](https://github.com/FRICK-ELDY/alchemy/issues/1248)
>
> [技術計画](../../memo/tech-fit-hardening-plan.md) · [実測計画 §3.4](../../memo/performance-measurement-plan.md#34-wan-転送経路の比較) · [音声負荷試験](../voice-safety/s-1114-voice-load-release-and-loss-harness.md)

**届ける結果：** 回線が乱れたとき、声が途切れるのか、手の動きが遅れるのか、両方なのかを同じ操作で再現できる。

## 保証する / しない

- **保証する**：現行 Zenoh over TLS/TCP の Release 基準を取り、QoS と転送方式を後から一つずつ変えて比較できる。試験網だけに障害を加え、アプリ内の合成損失と区別する。
- **保証しない**：実 WAN の品質、実機の口→耳や描画遅延、公開人数上限、本番経路の切替。既存の音声単体試験を置き換えない。

## 実装と完了条件

- [ ] 既存の WAN Compose・`client/voice-e2e-probe`・`.scripts/smoke-voice-load-e2e.sh` を再利用し、実 Host、Relay、操作する Guest、観測する Guest を接続する。入力、Grab、セル越境、編集確定、snapshot 復旧を固定シーンで繰り返す。合成音声を重ね、参加者数と実際の発話時間を記録する。
- [ ] 隔離した Linux 試験網などの指定区間だけに遅延・損失・揺れ・帯域上限を適用する。§3.4 の各条件を切り替え、終了・中断時に解除する。注入できない環境は理由を記録して未計測とし、無加工の成功結果で代用しない。
- [ ] 通番と接続世代で入力と反映を対応付ける。[計測カタログ A1](../../memo/measurement-catalog.md) に従い ACK 飛び越しを別計上する。通常のセル購読で未観測ならその旨を残し、診断用 Room 購読とは別系列にする。実 Frame の適用と合成トラフィックも区別する。
- [ ] 単調時計で同一端末の区間を測る。異なる時計を使う場合は同期方法・誤差上限を記録する。鮮度、最大無更新時間、再同期回数、編集の確定・失敗・結果不明、音声の送信・受信・破棄・再生数、Relay の CPU・メモリ・転送量を試行単位で出力する。
- [ ] JSON/CSV に計器版、コミット、ビルド、構成、実経路、負荷、注入値と実効値、試行 ID、標本数、p50/p95/p99/max、失敗・打切り理由を残す。資格情報・利用者 ID・会話内容・生の通信内容を含めない。欠測・ゼロ件・重複・全損・切断時の集計テストを通す。
- [ ] §3.4 の全条件を TLS/TCP で反復し、実行コマンド、記録票、匿名化した成果物の参照先を本書に残す。短い再現試験は CI、長時間の比較は手動実行とし、共有ランナーの速度を合否にしない。

後続：[s-1209](../wire-protocol/s-1209-zenoh-delivery-class-qos.md) で QoS、[s-1210](s-1210-zenoh-quic-mixed-reliability.md) で転送方式を変える。本番の計測点や接続が変わる場合は [現行コード地図](../../../0_doc/architecture/current/README.md) と該当保証表を同じ PR で更新する。
