---
id: s-911
slug: formula-dsl-parser-and-formatter
status: planned
area: [shared-sim, docs]
depends_on: [s-909]
---

# s-911 — Formula テキスト DSL パーサ・型検証器・正規化フォーマッタ（Dual Representation）

> 対応 Issue: [#911](https://github.com/FRICK-ELDY/alchemy/issues/911)

**届ける結果（体感 1 文）:** 人間が読み書きできる宣言的 Formula テキスト DSL（`bind` / `var` / `drive` / `on` / 型付き式・チャネル指定）を共通 AST へ決定論的にパース・型検証・正規化フォーマットでき、構文エラーや型エラー時は当該グラフのみ fail-closed で隔離される。

根拠: [dual-ast-kernel-plan.md](../../memo/dual-ast-kernel-plan.md)（Slice 3）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 宣言的 Formula テキスト DSL（`bind` 外部参照束縛、`var` 型付き状態変数、`drive` Dataflow 連続駆動、`on` Impulse イベントブロック、`.x/.y/.z/.w` チャネル指定、基本演算・`lerp`/`clamp`/`select`・`vec3`/`quat` リテラル）を Pure Rust（新規外部パーサクレート追加なし）で共通 AST へパースする | `SceneStore` への差分適用（Diff Apply）およびクライアント UI テキスト編集パネル（[s-912](s-912-formula-dsl-scene-diff-apply.md)） |
| 入力バイト上限（`MAX_DSL_TEXT_BYTES`）・最大ノード数（`MAX_LOGIC_NODES_PER_TICK`）・式ネスト深度上限（DoS ガード）を厳格に強制し、構文エラー・型不一致・未定義シンボル・Dataflow 循環依存・不正リテラルを行番号・列番号付き構造化エラーで fail-closed 返却する（`on` ブロック内の `StateVar` 更新はフィードバック辺として正当受理） | シェーダー用 WGSL 構文・Naga 検証・カスタム関数定義／ループ構文 |
| 共通 AST から正規化 Formula テキストを生成する決定論的フォーマッタ（`format_formula_dsl`）を提供し、子 Slot の `NODE_NAME` が空・非識別子文字を含む・グラフ内重複している場合も `n_<component_id>` へ正規化したうえで、「テキスト → パース・型検証 → AST → フォーマット → 再パース」の等価ラウンドトリップを保証する | ユーザーコメントや任意空白・書式スタイルの完全保持（正規化表現へ統一する） |
| 既存 S15 デバッグ用 S 式（`parse_dsl_text` / `to_dsl_text`）を破壊せず並存維持する | テキスト同時編集用の文字単位テキスト CRDT |

## 完了条件

- [ ] `client/shared-sim/src/dual_ast/ast/` に Formula DSL 字句解析・再帰下降パーサ（深度上限付き）・型検査器・AST 変換器が実装され、正常系（`bind` / `var` / `drive` / `on` / `.x..w` チャネル指定 / 算術・比較・論理・`lerp`/`clamp`/`vec3`/`quat` / トグル回路 `door_open = !door_open`）の単体テストが緑
- [ ] 正規化フォーマッタが実装され、`parse(format(ast)) == ast` のラウンドトリップ、および空／重複／非識別子 `NODE_NAME` を含むグラフからの決定論的正規化出力（常に byte-identical）テストが緑
- [ ] DoS / fail-closed テスト（`MAX_DSL_TEXT_BYTES` 超・ノード数超・深い括弧ネスト・型不一致・未定義変数・重複識別子・Dataflow 循環参照・非有限リテラル・制御文字）がすべてパニックせず構造化エラーを返すテストが緑
- [ ] 既存 `dsl.rs` の S 式ラウンドトリップテストがすべて緑のまま維持される
- [ ] `architecture/current/12_shared_sim.md` の `dual_ast/` 保証・非保証表を同一 PR で更新する
- [ ] 各変更ファイルが 500 行以下ルール（`check-pr-hygiene.sh`）を満たし、`cargo fmt` / `clippy -D warnings` / 全関連テストが通る

## 主変更境界

- `client/shared-sim/src/dual_ast/ast/`（`formula_lexer.rs` / `formula_parser.rs` / `formula_typecheck.rs` / `formula_fmt.rs` 等、500 行以下で保証単位分割）
- `client/shared-sim/src/dual_ast/tests.rs`
- [`12_shared_sim.md`](../../../0_doc/architecture/current/12_shared_sim.md)

← [設計計画書](../../memo/dual-ast-kernel-plan.md) · [s-909](s-909-formula-components-and-typed-ir.md) · [s-912](s-912-formula-dsl-scene-diff-apply.md)
