---
id: s-1253
slug: formula-state-compatibility
status: planned
area: [shared-sim, host]
depends_on: [s-912, s-1057, s-1112]
---

# s-1253 — 再編集時に互換な実行状態だけを引き継ぐ

> 対応 Issue: [#1253](https://github.com/FRICK-ELDY/alchemy/issues/1253) · [設計計画](../../memo/protoflux-formula-evolution-plan.md)

**届ける結果：** 配置を直してもカウンターは続き、ボタンや出力先を差し替えたときは以前の操作が新しい配線へ流れない。

## 保証する / しない

- **保証する**：同一ホストの再コンパイルで、編集スロットの再利用と実行状態の継承を別々に判定する。状態を継げないときも無関係な回路は維持する。
- **保証しない**：編集中の未確定案の実行、Undo による過去の発火の取り消し、引継ぎ形式の変更（[s-1254](s-1254-formula-handover-compatibility.md)）。

## 実装と完了条件

- [ ] `client/shared-sim/src/dual_ast/` の `diff/matcher.rs` と `kernel/{engine_state,formula_ir,effects}.rs` で同名異種の置換を再現する。Root・ComponentId・演算・型・状態版を照合し、状態種別ごとに維持・再初期化・取消を定義する。互換判定は再構築時に行う。
- [ ] 名前・位置・無関係なノードの変更では互換な変数と予約を維持。監視先の変更では初回基準を取り直し、書込先・フィールド・チャンネルの変更では前回値による抑止を解除する。周期設定の編集と入力値の通常変動を区別する。
- [ ] 待機中の後続の変更範囲を決め、直下だけでなく下流の宛先差し替えも試す。互換と証明できない予約は取り消し、残件数を一致させる。旧状態が新しい Root に移らないことを確認する。
- [ ] 3D 再結線、DSL の差分適用、削除・再生成、競合確定後の再構築を試す。定常時の確保試験を維持し、[現行コード地図](../../../0_doc/architecture/current/README.md) の 11・12 と該当保証表を更新する。
