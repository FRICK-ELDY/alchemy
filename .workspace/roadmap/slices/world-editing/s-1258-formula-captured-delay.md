---
id: s-1258
slug: formula-captured-delay
status: planned
area: [protocol, shared-sim, host, client]
surface: [desktop, vr]
depends_on: [s-1250, s-1252, s-1254]
---

# s-1258 — 発火時の値を予約ごとに保持する遅延を追加する

> 対応 Issue: [#1258](https://github.com/FRICK-ELDY/alchemy/issues/1258) · [設計計画](../../memo/protoflux-formula-evolution-plan.md)

**届ける結果：** 「ボタンを押したときの色を後で出す」と「後でその時点の色を出す」を明示的に作り分けられる。

## 保証する / しない

- **保証する**：既存 `Delay` を変更せず、別演算で受理した発火ごとに値と残り時間を対応付ける。満了時の書き込みはその時点の検証を受ける。
- **保証しない**：任意の実行位置への復帰、オブジェクト・参照 ID・権限の捕捉、実時間の精密な待機。

## 実装と完了条件

- [ ] **実装前の判断**：初版は `Bool`・`I32`・有限 `F32`・有限 `Vec3` に限定。捕捉値を読める継続の範囲、同時満了時の順序、型付き出力の表現、DSL 構文、演算番号、旧版の扱い、メモリ・転送上限を合意する。既存の Dataflow スロットを無条件に共有しない。
- [ ] `dual_ast/kernel/` で事前確保した予約領域を使い、既存 Delay と合わせて 1 ノード 8 件・全体 256 件・最長 3,600 秒を守る。不正値や超過で既存予約を上書きしない。新規予約は同じ tick で減算しない。
- [ ] 赤で発火後に青へ変更し、従来版は青、捕捉版は赤となる回路を 3D・DSL で往復する。複数予約、同時満了、0 秒、予算切れ、後続変更による取消、[交代時の復元](s-1254-formula-handover-compatibility.md) と不正な値・件数の拒否を試す。
- [ ] カタログ、型検査、保存・再読込、ホストの検証を揃える。[現行コード地図](../../../0_doc/architecture/current/README.md) の 07・10・11・12 と保証表、[信頼境界](../../../0_doc/architecture/trust-boundary.md) を更新し、破壊的変更時は `PROTOCOL_PIN` を更新する。
