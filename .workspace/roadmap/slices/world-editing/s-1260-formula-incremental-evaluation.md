---
id: s-1260
slug: formula-incremental-evaluation
status: planned
area: [shared-sim, host, ci]
depends_on: [s-1252, s-1253, s-1256]
---

# s-1260 — 変更通知と純粋式の差分評価を全走査と比較する

> 対応 Issue: [#1260](https://github.com/FRICK-ELDY/alchemy/issues/1260) · [設計計画](../../memo/protoflux-formula-evolution-plan.md) · [実測計画](../../memo/performance-measurement-plan.md)

**届ける結果：** 多数の回路を開いたとき、変化のない部分を省く方が実際に軽くなる条件を把握できる。

## 保証する / しない

- **保証する**：同じ初期状態と入力で全走査を対照にする。表示への通知削減と純粋式の再評価削減を別々に測る。
- **保証しない**：本番での実行器の並走・切替、部分コンパイル、C# との速度比較、VR 実機の表示速度。

## 実装と完了条件

- [ ] 固定データで 64・256・1,024 ノードの鎖、共有の多いダイヤ形、複数 Root を作成する。入力変更率 0・1・10・100% の実件数を記録し、Display 多数、外部フィールド変更、1 本の再結線を別条件にする。
- [ ] 試験専用の逆引きで連続源と変更源を区別する。時刻、エッジ、待機、Ring 2 の毎 tick 出力を止めない。[同一 tick の値](s-1252-formula-tick-semantics.md)、[再編集](s-1253-formula-state-compatibility.md)、[観測](s-1256-formula-host-observation.md) を含め、状態、発火順、予約、打切り、効果列を毎 tick 比較する。
- [ ] 同一機材・同一版の Release で測定前に許容回帰幅を記録。初回、暖機後、再構築を分けて交互に反復し、標本数、p50/p95/p99/max、確保回数・バイト、追加常駐量と実行命令数を残す。CI は同値性を判定し、共有環境の速度を合否にしない。
- [ ] 不一致、既存の無確保ケースへの新規確保、全件変化時の許容超過、疎な変更で利益が再現しない場合は該当案を見送る。手順・版・結果・採否を本書に残し、本番変更時は別スライスで [実行器の正本](../../../0_doc/architecture/current/12_shared_sim.md) を更新する。
