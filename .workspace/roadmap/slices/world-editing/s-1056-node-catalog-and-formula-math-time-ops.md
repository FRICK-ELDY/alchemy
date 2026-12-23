---
id: s-1056
slug: node-catalog-and-formula-math-time-ops
status: planned
area: [shared-sim, docs]
surface: [desktop, vr]
depends_on: [s-910, s-911]
---

# s-1056 — 共通 `NodeCatalog` 基盤と Formula 数学・ベクトル・時間ノード拡充

> 対応 Issue: [#1056](https://github.com/FRICK-ELDY/alchemy/issues/1056)

**届ける結果（体感 1 文）:** Formula / Shader 共通の階層カタログ `NodeCatalog` が定義され、三角関数・ベクトル演算・時間ノード（`Sin`/`Cos`/`Dot`/`Cross`/`Length`/`Normalize`/`Distance`/`ElapsedTime`/`DeltaTime` 等）を 3D ノード・Kernel 60Hz 評価・Formula DSL テキストの三面で往復利用できる。

根拠: [protoflux-node-and-text-plan.md](../../memo/protoflux-node-and-text-plan.md)（Slice 1）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `client/shared-sim/src/node_catalog/`（Pure Rust・`#![forbid(unsafe_code)]`・ゼロ外部クレート）に `NodeDomain`（`Formula` / `Shader`）、階層カテゴリパス（例: `["Math", "Trig"]`・`["Math", "Vector"]`・`["Input", "Time"]`・`["Flow", "Impulse"]`）、入力／出力ポート仕様、検索エイリアス、DSL 関数名を持つ静的カタログおよび決定論的検索・カテゴリ一覧 API を定義する | `NodeBrowser` 空間パネル UI や `FluxTool` スポーン処理（[s-1059](s-1059-node-browser-panel-and-spatial-spawn.md)） |
| `FormulaOp` と `DualAstKernel` の Dataflow 評価器に数学（`Sin`/`Cos`/`Abs`/`Min`/`Max`/`Pow`/`Sqrt`/`Mod`/`Floor`/`Ceil`/`Smoothstep`）・ベクトル（`Dot`/`Cross`/`Length`/`Normalize`/`Distance`）・時間（`ElapsedTime`/`DeltaTime`）を追加し、定常 tick ゼロアロケーションおよび `is_finite()`・ゼロ除算・負の平方根・ゼロベクトル正規化に対する fail-closed 抑制を保証する | Flow 制御ノード（`If`/`Sequence`/`Delay`）や `Display` 値観察ノード（[s-1057](s-1057-formula-flow-control-and-display-node.md)） |
| Formula テキスト DSL のパーサ・型検証器・正規化フォーマッタを全追加 `FormulaOp` に対応させ、`parse(format(ast)) == Ok(ast)` の 100% 決定論的往復を保証する | `ShaderNode` エントリのカタログ登録（[s-1063](s-1063-shader-node-catalog-browser-and-tool-integration.md)） |

## 完了条件

- [ ] `client/shared-sim/src/node_catalog/` が既存・新規すべての `FormulaOp` を漏れなく登録し、コンパイル時または単体テストで `FormulaOp` 全バリアントとの 1:1 網羅・重複キー禁止・カテゴリ階層走査・部分一致検索を検証できる
- [ ] 追加した数学・ベクトル・時間 `FormulaOp`（計 18 種）が `FormulaOp::from_u32` / `LABELS` / `formula_eval.rs` に実装され、正常値および敵対的入力（`NaN`/`±Inf`/0 除算/負 `Sqrt`/ゼロ長 `Normalize`）の fail-closed 単体テストが緑
- [ ] `ElapsedTime` / `DeltaTime` が `FormulaEvalContext` の `now_sec` / `dt` からゼロアロケーション評価され、`MAX_LOGIC_OPS_PER_TICK` 予算内で動作するテストが緑
- [ ] 追加した全ノードについて Formula DSL のパース・型検証・フォーマットの往復テスト（`parse(format(ast)) == Ok(ast)`）および型不一致エラーテストが緑
- [ ] `architecture/current/12_shared_sim.md` を同一 PR で更新する
- [ ] 各変更ファイルが 500 行以下ルール（`check-pr-hygiene.sh`）を満たし、`cargo fmt` / `clippy -D warnings` / 全関連テストが通る

## 主変更境界

- `client/shared-sim/src/node_catalog/`（新規：`mod.rs`, `entry.rs`, `formula.rs`, `query.rs`, `tests.rs`）
- `client/shared-sim/src/lib.rs`
- `client/shared-sim/src/dual_ast/ast/formula_types.rs`
- `client/shared-sim/src/dual_ast/ast/formula_dsl/`
- `client/shared-sim/src/dual_ast/kernel/{formula_eval.rs,formula_ir.rs}`
- [`12_shared_sim.md`](../../../0_doc/architecture/current/12_shared_sim.md)

← [設計計画書](../../memo/protoflux-node-and-text-plan.md) · [s-910](s-910-formula-dataflow-impulse-kernel.md) · [s-911](s-911-formula-dsl-parser-and-formatter.md) · [s-1057](s-1057-formula-flow-control-and-display-node.md)
