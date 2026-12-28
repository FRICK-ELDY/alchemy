---
id: s-1254
slug: formula-handover-compatibility
status: planned
area: [protocol, host, shared-sim]
depends_on: [s-1253]
---

# s-1254 — ホスト交代時に実行状態とグラフの互換性を照合する

> 対応 Issue: [#1254](https://github.com/FRICK-ELDY/alchemy/issues/1254) · [設計計画](../../memo/protoflux-formula-evolution-plan.md)

**届ける結果：** ホスト交代後も同じ回路のカウンターと待機は続き、古い回路で予約した操作は別の宛先に届かない。

## 保証する / しない

- **保証する**：受理済みの計画交代で [再編集時の互換規則](s-1253-formula-state-compatibility.md) を再利用する。不正な転送と、正当な編集により一部状態が非互換になった場合を区別する。
- **保証しない**：障害時の全イベントの一度限り配送、旧版との無条件接続、実時間時計や権限の引き継ぎ。

## 実装と完了条件

- [ ] 実装前に `protocol/proto/sim_state.proto` の `DualAstNodeState`、確定済みシーン版、状態版の対応を決める。旧送信側・旧受信側、未知版、情報欠落の受理・拒否条件と総バイト上限をレビューし、判定できない予約は再開しない。
- [ ] `protocol/src/decode_limits/` と `client/host-server/src/sim_state/handover.rs` で重複 ID、過大件数、非有限値、型・Root 不一致を試す。検証失敗を部分適用せず、既存の署名・権限・世代検証を維持する。
- [ ] 実際のエンコード・デコードを通し、同じ入力列の交代なし対照と変数・エッジ・満了順を比較。満了直前の交代で互換な予約が 1 回だけ発火し、再結線済みの予約は発火しない。既存 Logic の復元も回帰確認する。
- [ ] 破壊的変更時は `PROTOCOL_PIN` を更新。[現行コード地図](../../../0_doc/architecture/current/README.md) の 07・11・12、該当保証表と [信頼境界](../../../0_doc/architecture/trust-boundary.md) を同じ PR で更新する。
