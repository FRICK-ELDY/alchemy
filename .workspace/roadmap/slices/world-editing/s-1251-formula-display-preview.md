---
id: s-1251
slug: formula-display-preview
status: planned
area: [client, shared-sim]
surface: [desktop, vr]
depends_on: [s-1057]
---

# s-1251 — Display のプレビューを実測値と区別する

> 対応 Issue: [#1251](https://github.com/FRICK-ELDY/alchemy/issues/1251) · [設計計画](../../memo/protoflux-formula-evolution-plan.md)

**届ける結果：** 回路を開いたとき、表示された 0 が初期状態の計算結果なのか、値を取得できていないのかが分かる。

## 保証する / しない

- **保証する**：クライアントが時刻ゼロ・初期状態で再計算した値にはプレビューと表示し、値なしを数値で代用しない。
- **保証しない**：ホストの実行状態の再現、経過時間の推測、遠隔購読。実測表示は [s-1257](s-1257-formula-live-display.md) で扱う。

## 実装と完了条件

- [ ] `client/app/src/dual_editor/{extract/formula.rs,label_pack.rs,pack.rs}` の表示値とキャッシュに出所・取得状態を持たせる。色だけに頼らず、狭いカードや桁の多い値でも識別できるようにする。
- [ ] `ElapsedTime`、反転済み `StateVar`、定数 0、`false`、未結線、計算失敗を並べる。ホストとの差があり得る値をライブ扱いせず、切断・再配線・Pack/Unpack で以前の値が残らないことを試す。
- [ ] 同一回路の表示切替前後で実行状態、Ring 1/2 の効果列、`scene_rev` が不変。Packed 時の描画なしを維持し、Desktop・XR のラベルを確認する。
- [ ] [クライアント保証表](../../../0_doc/architecture/client.md) と [表示経路](../../../0_doc/architecture/current/10_client_app.md) に出所と非保証を反映する。
