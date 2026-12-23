---
id: s-1062
slug: formula-dsl-flow-syntax-and-catalog-completion
status: planned
area: [shared-sim, client, docs]
surface: [desktop, vr]
depends_on: [s-1056, s-1057, s-1061]
---

# s-1062 — Formula DSL の Flow / Display 構文拡充と `NodeCatalog` 連動補完・テンプレート挿入

> 対応 Issue: [#1062](https://github.com/FRICK-ELDY/alchemy/issues/1062)

**届ける結果（体感 1 文）:** `if / else`・`delay(sec) { ... }`・`sequence { ... }`・`display(expr)` を Formula テキスト DSL と 3D ノード間で 100% 往復でき、コードエディタ上で `NodeCatalog` 連動の関数補完と雛形テンプレート挿入が使える。

根拠: [protoflux-node-and-text-plan.md](../../memo/protoflux-node-and-text-plan.md)（Slice 7）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| Formula テキスト DSL（`formula_dsl`）のレキサー・パーサ・型検証器・正規化フォーマッタおよび `dual_ast/diff` を拡張し、`if (cond) { ... } else { ... }`・`delay(sec) { ... }`・`sequence { ... }`・`display(expr)` と `FormulaNode` 子 Slot 群（`FORMULA_NODE_IMPULSE_IN_SLOT` 含む）の 100% 決定論的往復（`parse(format(ast)) == Ok(ast)`）を保証する | ユーザー定義関数・再帰・`while` ループ・動的配列の導入 |
| `client/shared-sim/src/node_catalog/` にプレフィックス一致の関数補完候補・ポートシグネチャ文字列・用途別スターターテンプレート（例: トグル回路・時間アニメ・ボタン遅延アクション）の静的照会 API を追加する | AI サーバー呼び出しによるクラウドコード生成（ローカル決定的カタログ補完のみ） |
| `client/app/src/code_editor/` に `NodeCatalog` 連動のインライン補完ポップアップ（候補選択で関数名＋引数プレースホルダ挿入）とテンプレート挿入アクションを統合する | `Shader` DSL 用の補完データ登録（[s-1063](s-1063-shader-node-catalog-browser-and-tool-integration.md) で同一仕組みへ接続） |

## 完了条件

- [ ] `if / else`・`delay(sec) { ... }`・`sequence { ... }`・`display(expr)` を含む Formula グラフの DSL フォーマット → 再パース → AST Diff Apply → 3D ノード構成一致の往復テストが緑
- [ ] 非 `Bool` 条件の `if`・非 `F32` 引数の `delay`・ネスト上限超過などの構文／型エラーが構造化診断（行・列付き）で fail-closed 拒否され Op 0 件になるテストが緑
- [ ] `node_catalog` の補完クエリ・シグネチャ整形・テンプレート出力の単体テストおよび全テンプレートが自前の DSL パーサ・型検証器をエラー 0 で通る検証テストが緑
- [ ] `code_editor` の補完ポップアップ開閉・候補フィルタ・確定挿入・キャンセルおよびテンプレート挿入の単体テストが緑
- [ ] `architecture/current/{10_client_app.md,12_shared_sim.md}` を同一 PR で更新する
- [ ] 各変更ファイルが 500 行以下ルール（`check-pr-hygiene.sh`）を満たし、`cargo fmt` / `clippy -D warnings` / 全関連テストが通る

## 主変更境界

- `client/shared-sim/src/dual_ast/ast/formula_dsl/{lexer.rs,syntax.rs,parser/,typecheck/,formatter.rs}`
- `client/shared-sim/src/dual_ast/diff/`
- `client/shared-sim/src/node_catalog/`
- `client/app/src/code_editor/`
- [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md) · [`12_shared_sim.md`](../../../0_doc/architecture/current/12_shared_sim.md)

← [設計計画書](../../memo/protoflux-node-and-text-plan.md) · [s-1056](s-1056-node-catalog-and-formula-math-time-ops.md) · [s-1057](s-1057-formula-flow-control-and-display-node.md) · [s-1061](s-1061-code-editor-panel-ui-and-diagnostics.md)
